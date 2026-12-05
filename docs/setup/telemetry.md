# Telemetry

Telemetry shows where your agents' tokens and hours go: how much of the work is overhead, how long sessions sit at usage limits, which long commands run twice. foremAIn exports nothing unless you give it an endpoint, so the smallest setup is none at all. When you want it, run the store recipe on your always-on machine: one OpenTelemetry Collector and one ClickHouse database, both on your own hardware. The risk is small because only counts, classes, identifiers and hashes are exported, never prompt text, command lines or file contents, and the store listens on your private network and on localhost only.

Status: the export, the live path, the store recipe and the saved queries are written (design 26).

## What you can skip

| Piece | Skip it until |
|---|---|
| All of it | You want numbers about your agent work |
| The store recipe | You already run an OpenTelemetry back end (Grafana, Jaeger, an LLM observability tool): point the endpoint at it instead. The saved queries are ClickHouse SQL and do not carry over |
| The flush timer | Every agent tool you use runs foremAIn's hooks |

## Steps

| Step | On | Do |
|---|---|---|
| 1 | The always-on machine, with Docker | Copy `templates/observability/` from the foremAIn repository |
| 2 | Same | `PRIVATE_ADDR=<this machine's tailnet address> docker compose up -d`. The collector binds that address and `127.0.0.1` on port 4318; ClickHouse binds `127.0.0.1` only (ports 18123 and 19000). ClickHouse is capped at 7 GB of memory, the collector at 1 GB |
| 3 | Every machine | Set the endpoint: `OTEL_EXPORTER_OTLP_ENDPOINT=http://<store machine's tailnet address>:4318` in the agents' environment, or `{"endpoint": "..."}` in `~/.config/foremain/otel.json` |
| 4 | Every machine, once | `foremain otel export --backfill --since 30d` sends the last 30 days from the records already on disk |
| 5 | Every machine where a tool does not run foremAIn's hooks | A systemd user timer or launchd agent running `foremain otel flush` every 2 minutes |
| 6 | The store machine | `foremain otel report --days 30` prints the saved queries as tables |

The live path fails open: an unreachable collector or a full disk never changes or delays a guard's decision.

## What is exported and what never is

| Exported | Never exported |
|---|---|
| Token counts, durations, timestamps, exit status | Prompt, reply and thinking text |
| The activity class of each call and its group (work, overhead, other) | Command lines, tool input and output |
| The program of a shell command when it is on a fixed list (`git`, `cargo`, `gh`, `ssh`, ...), otherwise `other` | Script names and file paths |
| A 16-character hash of each command, so repeats can be counted | File contents |
| The repository's directory name, the branch and the track | Full working-directory paths, which contain your home directory |
| Session, request and tool-call ids | The text of a guard's refusal (only the guard id) |
| Machine load, memory and disk headroom | |

A test fills every text field of fixture records with marker strings and fails if any marker appears in the export.

## Where the secrets live

The store holds no secret. ClickHouse's default user has no password and accepts connections only from localhost; the collector takes OTLP (the OpenTelemetry protocol) over HTTP with no authentication on your private network, which WireGuard already encrypts. Anyone on your tailnet can therefore send spans to the collector: keep the tailnet to your own devices, or restrict port 4318 to your machines in the tailnet's access policy.

## Turn it off

| Do | Effect |
|---|---|
| Unset `OTEL_EXPORTER_OTLP_ENDPOINT` and remove `otel.json` | Nothing more is exported; the hook writes nothing extra |
| `docker compose down` | Stops the store; data stays in its volumes |
| `docker compose down -v` | Deletes the data |

## The risk, and why it is acceptable

**What an agent can learn or do:** an agent on a machine can read its own exported numbers, as it can read the records on disk they come from.

**What it cannot do:** read your prompts or commands from the store, because they were never sent; reach ClickHouse from another machine.

**What limits it:** the privacy rule and its test; binding to private addresses only; the data never leaves your hardware.

**What is left to you:** who is on the tailnet that can reach port 4318, and how long you keep the data.
