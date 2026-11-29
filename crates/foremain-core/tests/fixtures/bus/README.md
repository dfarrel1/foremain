# Bus wire fixtures

Captured from today's tools, not written by hand. `tests/bus_wire.rs` replays them.

| File | Written by | How |
|---|---|---|
| `go-events.json` | The Go bus package of `agent-bus` (`bus.Event` marshalled with `encoding/json`, `bus.NewID`, `bus.DerivedID`, `Event.Validate`), commit `05477895ca4a` | A one-off Go program built against that commit marshalled a set of events (every field, Go's escaping cases, a shared event, an acknowledgement, four recipient kinds, two invalid events, a time zone offset) and two version 1 lines as `work bus` writes them. Each fixture records the line, its ID, the ULID's milliseconds and whether `Validate` accepted it |
| `abusd-envelopes.json` | `abusd` built from the same commit | `abusd run` with a sandbox `HOME`, party `acme`, machine `host-a`, a fixed machine key (32 bytes of `0x07`, a test key), and the valid lines of `go-events.json` in its namespace files. The file holds the key's seed, the `trust.json` entry `abusd keygen` printed, and the envelopes the daemon wrote to its envelope store |

To capture again after a deliberate format change, rerun both steps against the new commit and review the diff of these two files.
