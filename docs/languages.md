# Languages

Rust is the default language of foremAIn. Another language is used only where it is clearly appropriate to a degree that warrants departing from the default: it is the host's native extension language, it is a markedly better fit for the job, or it gives a far simpler result. Never because of happenstance, convenience, or what the code happened to be written in before.

This page mirrors section 6 of [design.md](design.md). CI (`cargo xtask languages`) refuses any file whose extension, or whose name when it has no extension, is not in the Extensions column below.

| Language | Extensions | Where | Reason |
|---|---|---|---|
| **Rust** (default) | `.rs` | Every crate: CLI, hook handlers, guards, adapters' parsing and rendering, bus, daemon, TUI, shared logic, and the lens logic compiled to `wasm32-unknown-unknown` | One type system and test suite across native and WebAssembly; memory safety for a tool that parses untrusted input (commands, transcripts, bus lines from other machines); a single static binary starts in milliseconds, which matters for hooks that run on every tool call |
| **TypeScript** | `.ts`, `.tsx` | `adapters/claude-code/lens/` (entry and renderers, budget 400 lines, no decision logic); `adapters/opencode/` and `adapters/pi/` (each one file that forwards events to `foremain hook`) | The host's native extension language: the Claude Code mod runtime, OpenCode plugins and pi extensions load TypeScript. Each file only wires events and calls `foremain` or `foremain.wasm` |
| **HTML** | `.html` | `skills/closeout/report-template.html`: the close-out report page every harness that can publish a page starts from | The report is a page a person opens cold; one template keeps every report the same shape. It holds no script |
| **Shell** | `.sh` | `install.sh`; the one-line `command` strings in harness hook configs | `install.sh`: a first install has nothing else to run. Hook commands: the harness runs them through a shell; each is `foremain hook --harness <h> <event>` |
| **Markdown** | `.md`, `.mdc` | Skills, agents, practices, templates, docs; `.mdc` is Cursor's rules format | Every harness reads instructions and skills as Markdown |
| **YAML / JSON / TOML** | `.yaml`, `.yml`, `.json`, `.jsonl`, `.toml`, `.lock`, `.tsv` | Config, schemas, workflows, `Cargo.toml`, `Cargo.lock`, loop results, recorded harness transcripts (JSON Lines) as test fixtures | Data, not code |
| **HCL (Terraform)** | `.tf`, `.tftpl`, `backend.hcl.example` | `templates/remote-workers/` only: example host definitions a person copies into their own infrastructure repository; the `.tftpl` is the first-boot idle-stop script Terraform renders into a host's user data | Terraform is the format a person's infrastructure tooling reads, and a fresh host runs only what cloud-init hands it; foremAIn never runs these files (design 23.13) |
| **SQL and ClickHouse configuration** | `.sql`, `.xml` | `docs/observability/queries/`: the saved queries `foremain otel report` runs; `templates/observability/clickhouse/`: the store recipe's server and user settings (design 26.4, 26.5) | ClickHouse reads SQL and its own XML configuration; foremAIn sends the SQL to ClickHouse over HTTP and never parses either |
| **HTML / CSS / JavaScript** | `.html`, `.css`, `.js`, `.webmanifest`, `.svg` | `crates/foremain-serve/web/`: the phone page's shell (design 11.2), one JavaScript glue file and a service worker, embedded in the binary | The phone's browser runs only these. The glue renders what the server returns and sends the allowed actions; no decision logic |
| **Plain files** | `LICENSE-MIT`, `LICENSE-APACHE`, `.gitignore`, `.gitleaksignore` | License texts, git configuration, and the secret scanner's list of known test fixtures | Text, not code |

Go and Python leave the tree when their tools reach parity; nothing in foremAIn is written in them.
