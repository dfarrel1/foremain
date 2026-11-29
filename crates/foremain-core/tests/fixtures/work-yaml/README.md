# work YAML corpus

Produced by the `work` tool's own record structs and encoder settings (Go,
`gopkg.in/yaml.v3` 3.0.1, `SetIndent(2)`); `tests/work_yaml.rs` requires
foremAIn's serializer to give the same bytes.

| File | Holds |
|---|---|
| `strings.json` | 1,700 strings: every ASCII character, indicator combinations, YAML 1.1 and 1.2 look-alikes of other types, line-break and Unicode edge cases, 1,500 seeded random strings. For each, the encoder's output (after the fixed header lines) with the string in a track's `notes` and `scope` and in a completed record's `summary` |
| `records.json` | Whole records: every field, zero times, zone offsets, fractional seconds, swept commits |
| `normalize.json` | Hand-written files and how `work` rewrites them; `error: true` marks files `work` refuses to read |

The generator is Go and lives outside this repository, which carries no Go
(`docs/languages.md`); its source is in the pull request that added this file.
