# foreleaf: pages that people and agents both read and answer

**Status:** designed, not built. This document is written; no code, schema file, server or service exists. Status words follow `docs/design.md`: **built**, **written**, **designed**, **not built**. Every part below is designed unless it says otherwise. The decisions in section 15 were settled on 8 December 2026. foreleaf is the working name.

foreleaf turns what an agent produces into one HTML file. A person opens it on any device and answers with buttons, choices and text boxes. The same file carries its facts as typed JSON, so another agent reads exactly what the person saw. The answer returns to the agent as a typed event.

The design is a small kernel with layers on top. The kernel (section 1) runs on one computer with no account, network or service, and is built first. Every later part, the hosted service included, is a layer that uses the kernel's page format and event format unchanged (section 4).

## 1. The kernel

The kernel is eight commands in the `foremain` binary, one file format and one event format. An agent makes a page, a person answers it, the agent reads the typed answer.

| Command | Does | Exit |
|---|---|---|
| `foremain leaf build --data <json\|-> --template <name\|file> [-o page.html]` | Makes a page from data and a template. `build <page.html>` stamps a hand-written page with the runtime and CSP. The same input gives the same bytes | 0; 1 refused |
| `foremain leaf check <page.html>` | Verifies a page (2.2). Every refusal prints a code, a line and the command that fixes it | 0 clean; 1 refused |
| `foremain leaf get <page.html> [--data\|--manifest\|--digest]` | Reads a page as data, without a browser | 0; 2 not a page |
| `foremain leaf open <page.html> [--phone] [--timeout 30m]` | Serves the page on loopback, collects answers in its inbox, prints the submitted answer on stdout and exits | 0 answered; 4 timed out |
| `foremain leaf wait <page.html\|digest> [--timeout 30m]` | Blocks until the page's inbox holds a submitted answer and prints it. `open` is `wait` plus a server | 0 answered; 4 timed out |
| `foremain leaf events <page.html\|digest> [--since <seq>] [--follow] [--state] [--match <expr>]` | Prints the inbox as JSON lines; `--state` prints the latest value of each control | 0 |
| `foremain leaf answer <page.html> <control>[=<value>]... \| -` | Appends an answer from the terminal (a bare control name presses a button or submit), or answers copied out of a page (`-` reads them on stdin) | 0; 1 refused |
| `foremain leaf explain <code>` | Prints what a `LEAF-` code means, its cause and its fix | 0 |

Every command reads stdin where it takes a file, writes its result to stdout and messages to stderr, takes `--json`, and prompts for nothing.

**The file.** A page is ordinary HTML with a manifest, a data block, the visible page and one standard script.

```html
<!DOCTYPE html>
<html lang="en" data-leaf="1">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'sha256-<runtime hash>'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">
<title>Release plan for 0.4</title>
<script type="application/leaf-manifest+json" id="leaf-manifest">
{"schema": "leaf.manifest.v1",
 "title": "Release plan for 0.4",
 "data_schema": {"type": "object", "required": ["version", "steps"]},
 "controls": [
  {"id": "approve", "kind": "choice", "label": "Ship this plan?", "options": ["yes", "no", "change"]},
  {"id": "notes", "kind": "text", "label": "What should change?", "show_if": {"approve": "change"}},
  {"id": "send", "kind": "submit", "controls": ["approve", "notes"]}]}
</script>
<script type="application/leaf-data+json" id="leaf-data">
{"version": "0.4", "steps": [{"name": "migrate the event store", "risk": "medium"}]}
</script>
</head>
<body>
<h1>Release plan for <span data-leaf-bind="/version">0.4</span></h1>
<ol>
<li><span data-leaf-bind="/steps/0/name">migrate the event store</span> (<span data-leaf-bind="/steps/0/risk">medium</span> risk)</li>
</ol>
<div data-leaf-control="approve"></div>
<div data-leaf-control="notes"></div>
<div data-leaf-control="send"></div>
<script id="leaf-runtime">/* standard runtime 1.0.0, inserted by build */</script>
</body>
</html>
```

**The event.** Each answer is one JSON line.

```json
{"schema": "leaf.event.v1", "page": "sha256:9f2c41d07a3e...", "control": "send", "kind": "submit",
 "value": {"approve": "change", "notes": "hold the migration until Monday"},
 "viewer": "v:7Hq2xZ", "id": "b5d0f1c2-4c1e-4d0e-9a5b-1f2e3d4c5b6a", "at": "2026-12-08T10:04:11Z", "seq": 3}
```

**The first win,** as a terminal session. The agent builds the page and waits; the person taps "change" on a phone, types a note and presses Send; the agent has the typed answer.

```console
$ foremain leaf build --data plan.json --template approve -o plan.html
plan.html  sha256:9f2c41d07a3e  11.8 KiB  3 controls
$ foremain leaf check plan.html
ok  sha256:9f2c41d07a3e  3 of 3 data values bound
$ foremain leaf open plan.html --phone --timeout 30m | jq -r '.value.approve, .value.notes'
open: https://laptop.example.org/leaf/9Xw3kTq0Zr8bV1sYc2dMfA  (QR code above; waiting up to 30m)
change
hold the migration until Monday
$ foremain leaf get plan.html --data | jq -r '.steps[0].name'
migrate the event store
```

**What the kernel leaves out.** Encryption and keys, internet links, accounts, revisions, a daemon, a database, script written by the page's author, and WebAssembly inside the page. What is needed arrives in a named layer (section 4), and no layer changes a page or an event the kernel made.

**Size.** The kernel is one crate, `foremain-leaf`, under 3,000 lines of Rust; a runtime under 400 lines of JavaScript, about 12 KiB in each page; and a viewer under 150 lines. Its state is two kinds of file: pages, and one `events.jsonl` per page.

## 2. The kernel in detail

### 2.1 Page format

A page is an HTML5 document with four marked parts. A browser shows it; a machine reads the manifest and data block without running anything.

| Part | Rule |
|---|---|
| `data-leaf="1"` on `<html>` | The format's major version |
| Manifest | Exactly one `script#leaf-manifest` of type `application/leaf-manifest+json`, valid against `schemas/leaf-manifest.v1.json` |
| Data block | Exactly one `script#leaf-data` of type `application/leaf-data+json`: the page's facts, valid against the manifest's `data_schema`. Both blocks are HTML data blocks, which a browser never executes. The serializer writes `<` as `<`, so JSON cannot close the element |
| Visible page | Any HTML and CSS. No external resources: images and fonts are `data:` URIs |
| Runtime | One inline script, byte-identical to a released runtime, pinned by its hash in the CSP. Authors write no script in format version 1 |

| Manifest field | Meaning |
|---|---|
| `schema`, `title` | Required |
| `data_schema` | A JSON Schema (2020-12), inline; no remote `$ref`, so a reader needs no network |
| `controls` | The declared interaction points (2.3). Absent means a read-only page |
| `replaces`, `expires` | Optional: the digest of the page this one revises (layer 1); when stores delete the page (layer 2) |
| `links` | Optional: origins the page may link to; the viewer confirms each with the full address |
| `made_by` | Optional labels: the tool, a purpose, an OpenTelemetry trace id. Never an account, a person's name or a host |

Every interaction is a declared control the standard runtime draws, so the runtime is the only code that runs, its hash is known, and a page cannot send anything a control does not report. The runtime makes no decision: the receiving Rust code validates every event, which keeps foremAIn's rule that logic stays in Rust (`docs/design.md` section 6) without WebAssembly in each page.

An element with `data-leaf-bind="<JSON pointer>"` shows one value from the data block, written as `data-leaf-format` says (`text`, `number`, `date`, `percent`, `list`). The text is already in the saved file, so the page reads correctly with scripts off.

### 2.2 The check

`foremain leaf check` refuses a page whose visible values disagree with its data. `build`, `open` and `publish` run it first.

| Code | Refuses |
|---|---|
| `LEAF-001` | Manifest or data block missing, duplicated or unparseable |
| `LEAF-002`, `LEAF-003` | Manifest invalid against its schema; data invalid against `data_schema` |
| `LEAF-010`, `LEAF-012` | A bind pointer that does not resolve; bound text that differs from the formatted data value |
| `LEAF-020` | A control drawn but not declared, declared but not drawn, or drawn twice |
| `LEAF-030` | A runtime that is not a released version, byte for byte |
| `LEAF-031`, `LEAF-032` | An external resource reference; any script other than the runtime |
| `LEAF-033` | A password field or an `autocomplete` value for credentials or cards |
| `LEAF-040` | A page over 2 MiB |

A refusal names its fix:

```console
$ foremain leaf check plan.html
plan.html:19  LEAF-012  bound text differs from data
  page: "0.5"    data /version: "0.4"
  fix:  foremain leaf build plan.html --rebind
1 refusal
```

Unbound prose is allowed, and `check` reports the share of data values bound without refusing on it. The guarantee is that wherever the page shows a fact the data holds, the two agree.

The codes live in one catalogue, `crates/foremain-leaf/errors.yaml`, compiled into the binary so `explain` works offline; `docs/leaf-errors.md` is generated from it, and CI refuses a code missing from it.

### 2.3 Controls and events

Every use of a control becomes one event (the example in section 1). The inbox is append-only.

| Field | Meaning |
|---|---|
| `page` | The digest of the exact bytes the person was looking at. Stamped by the receiver (the inbox or `answer`), never by the page |
| `control`, `kind`, `value` | What was touched and its new value; the receiver validates it against the control's declaration and refuses an invalid event with `LEAF-050` |
| `viewer`, `id` | A random id per browser per page, never a device fingerprint; a random UUID per event, so a retried post is stored once |
| `at`, `seq` | The viewer's clock; a per-page counter the receiver adds, the cursor for `--since` |

| Control kind | `value` |
|---|---|
| `button`, `toggle` | `true`; `true` or `false` |
| `choice`, `multi`, `rank` | one option; a list of options; the options in order |
| `text` | a string up to `max_length` (at most 4,000) |
| `number`, `date`, `range` | a number or an ISO 8601 date |
| `filter` | none: it shows only matching rows and sends no event |
| `submit` | the listed controls' values as one object |

`events --state` folds the log: for each control, the latest event by `seq`, per viewer. `wait` returns on a `submit`; `wait --any` returns on any event. An event is at most 8 KiB and a page takes at most 10,000.

Every event has an address, `<page digest>/<control>`, and `--match` takes an expression over it with `*` for one part and `**` for any number: `--match '*/send'` is every submit on every page. Recipe triggers (layer 5) and fabric keys (layer 7) use the same expressions.

### 2.4 The viewer and the inbox

A page never touches the network. A viewer, a small fixed page, frames it in an iframe with `sandbox="allow-scripts"` and no `allow-same-origin`; the runtime hands each event to the viewer by `postMessage`, and the viewer delivers it. A layer that changes how answers travel replaces the viewer and leaves the page alone.

| Viewer | Delivers events to | Layer |
|---|---|---|
| `open`'s viewer on `127.0.0.1` | The inbox, `${XDG_STATE_HOME}/foremain/leaf/<digest>/events.jsonl` | kernel |
| None: the file opened from disk | "Copy your answers" puts the events on the clipboard as JSON; `leaf answer page.html -` validates and appends them | kernel |
| The sealing viewer | A sealed event log on a server | 2 and above |
| A chat host that renders MCP Apps | The host, which calls `leaf_answer` | 1 |

The viewer protocol, `leaf.viewer.v1`, is three messages: `ready` (viewer to page, with saved state), `event` (page to viewer) and `result` (stored, or not sent). Any program that implements them can show a page and collect its answers.

`open` listens on loopback only, on port 4174 unless `--port` says otherwise, under a path holding 128 random bits. `--phone` prints the page's address under the origin already declared for `foremain serve` (`serve.proxy`) with a QR code; the tailnet's HTTPS front end forwards `/leaf/` to that port, set up once, which is the route `docs/design.md` 11.3 gives the phone page. Plain HTTP is never offered to another device. An answer the viewer cannot deliver shows "not sent", is retried for 10 minutes, then falls back to "copy your answers".

### 2.5 Digests and deterministic output

A page's identity is the SHA-256 of its bytes, written `sha256:<64 hex>` and accepted as any unambiguous prefix of 12 or more characters. `build` writes no clock and no random value, so the same data, template and runtime version give the same digest on any computer. An event names the digest it answers, so an agent knows which exact page a person approved. A revised page is a new file whose `replaces` names its predecessor.

### 2.6 Versions

The page format and the event format are the two stable contracts. Each carries a major version (`data-leaf="1"`, `leaf.manifest.v1`, `leaf.event.v1`); the schemas live in `schemas/`, generated from the Rust types by `cargo xtask schemas` and held by its `--check` gate. Readers ignore fields they do not know. A breaking change is a new major version with a new runtime; every released runtime's hash stays in the binary, so old pages keep passing `check`. Every `--json` output is a versioned schema as well.

### 2.7 Requirements and the kernel's exit test

| Requirement | Number |
|---|---|
| First use | From install to an answered page in under 5 minutes, with no account and no network |
| `build` and `check` | Under 1 s for a 1 MiB page |
| An answer reaches `open` or `wait` | Within 2 s of the tap |
| Determinism | Two builds of the same input on Linux and macOS give the same digest |
| Size | Page at most 2 MiB; runtime at most 16 KiB; crate under 3,000 lines |

The exit test of stage L1 runs in under 10 seconds with no browser and no person: `build`, `check`, `open` in the background, then `answer plan.html approve=yes send`, after which `open` prints the event and exits 0. A second run confirms the digest is unchanged.

## 3. How the kernel is extended

Four small contracts let foremAIn and other people extend the kernel without changing it.

| Contract | What it is | An extension is |
|---|---|---|
| **Template** | An HTML file with bindings, a manifest and a `data_schema`. `build --template <file>` fills it | A new kind of page, as a file anyone writes. Built in: `approve`, `choose`, `report` |
| **Source** | Any program that prints JSON on stdout: `foremain top --json \| foremain leaf build --data - --template top` | A page built from a tool's output. The kernel has no source plugins; the pipe is the plugin |
| **Event stream** | `events --follow --json` prints one `leaf.event.v1` per line; `answer -` accepts them | Any program that reads the stream (a bot, a connector) or writes it (another way to answer) |
| **Viewer and store** | The three `leaf.viewer.v1` messages, and a `Store` trait of five calls: put a page, get a page, append an event, read events since a cursor, delete | Another place to show pages or keep them: files (kernel), an HTTP server (layer 2), a fabric (layer 7) |

**One list of verbs.** Each verb is defined once in `crates/foremain-leaf/src/verbs.rs`: its name, arguments and output schema. The CLI, the MCP tools, the HTTP routes and the rows of `docs/commands.md` are generated from that list, and `cargo xtask leaf-surface --check` refuses a difference in CI. An MCP tool therefore has the same name, arguments and JSON as the command a person types.

**Conformance.** `tests/leaf-conformance/` holds pages that must pass `check` and pages that must be refused, each with its expected code. A generator written by someone else conforms when `check` passes its output; a reader conforms when it extracts the same data and controls from the corpus.

## 4. The layers

Each layer is built in one stage (section 14). No layer changes the page format, the event format or a kernel command's behavior; a layer that needs more adds an optional manifest field, a viewer, a store or a verb.

| Layer | Adds | Stage | Section |
|---|---|---|---|
| 0. Kernel | Build, check, read, answer, wait, on one computer | L1 | 1 to 3 |
| 1. Adapters | The same verbs as MCP tools and HTTP routes; delivery into a foremAIn session; revisions | L2 | 5 |
| 2. Sealing and a private-network server | Encryption, links, expiry, revoke, passcode, `publish` | L3 | 6 |
| 3. foremAIn pages | The work graph, `foremain top` and OpenTelemetry as pages whose answers act | L4 | 7 |
| 4. Hosted service | Internet links, accounts, zero knowledge, abuse handling, audit, export, early access | L5 | 8, 12 |
| 5. Integrations | Recipes, the customer's runner, connectors | L5 | 9 |
| 6. Teams | Team vault, SSO, SCIM, roles, customer-held keys, signed-in viewers | L6 | 8.3, 8.4 |
| 7. goatcore network backend | Grant-sealed pages on a goatcore network, workload identity, federation | L7, on customer demand | 10 |

Layers 0 to 3 are open source in this repository and complete for one person. Layers 4 to 6 are the hosted service: the viewer, sealing, key handling and runner are open source; accounts, billing, abuse tooling and notice routing live in a separate private repository.

## 5. Layer 1: adapters

Adapters let an agent in any harness use the kernel without a shell, and bring an answer into a waiting foremAIn session.

| Adapter | What it is |
|---|---|
| `foremain leaf mcp` | MCP over stdio. One tool per verb, generated from the verb list: `leaf_build`, `leaf_check`, `leaf_get`, `leaf_open`, `leaf_wait` (with `wait_seconds`, up to the client's tool timeout), `leaf_events`, `leaf_answer`, `leaf_explain`, and each later layer's verbs as they arrive. For a host that renders MCP Apps, `leaf_open` also returns the page as a `text/html;profile=mcp-app` resource, so the person answers inline |
| HTTP API | The same verbs on `open`'s loopback listener |
| foremAIn asks | `foremain asks raise --leaf <page>` ties a page to an ask. A submit is delivered into the asking session's next turn by its `prompt.submit` hook, the path phone answers take (`docs/design.md` 11.1). `foremain wait leaf <page>` joins the existing `foremain wait` family |
| Revisions | `foremain leaf revise <old> <new.html>` checks that `new` names `old` in `replaces` and serves it at the same address. An open viewer polls every 25 s and swaps the page in place, keeping unsent answers; each event names the digest it answered. At most one revision per 15 s; the latest 10 are kept |

Events reach agents framed as input from a page viewer, never as instructions (`docs/design.md` 14.2). Delivery is at least once: a reader re-reads from its last `seq`, and duplicates are dropped by `id`.

## 6. Layer 2: sealing and a private-network server

Layer 2 lets a page leave the computer that made it. `foremain leaf publish` seals the page and uploads it to a server that stores only ciphertext; `foremain leaf serve` is that server for one person's private network. Layer 4 runs the same server code on the internet.

| Command | Does |
|---|---|
| `foremain leaf publish <page.html> [--ttl 7d] [--passcode] [--burn] [--notify <url>] [--to <server>]` | Check, seal, upload; prints the link. Keeps the owner's keys in `${XDG_STATE_HOME}/foremain/leaf/owned/<id>.json`, mode 0600 |
| `foremain leaf serve` | The server. It refuses a public listen address: public hosting needs abuse handling |
| `foremain leaf revoke <id>`, `list`, `seal`, `unseal` | Delete now; list owned pages; sealing for scripts |

`wait`, `events`, `get` and `revise` accept a link and decrypt locally.

### 6.1 The envelope: sealed once, one slot per reader

A sealed page is `leaf.sealed.v1`: the page encrypted once with AES-256-GCM under a random content key, and a header of slots, each holding the content key wrapped for one reader. A later layer adds a kind of slot and never a second envelope.

| Slot kind | The content key is wrapped under | Layer |
|---|---|---|
| `link` | A key derived from K, 32 random bytes in the link's fragment (`#k=`), which browsers never send to a server | 2 |
| `passcode` | K combined with Argon2id(passcode, salt = link id, 64 MiB, 3 passes), so the link alone does not open the page | 2 |
| `device` | A member's user or team key, with HPKE (RFC 9180) over a hybrid X25519 and ML-KEM-768 KEM (8.3) | 4, 6 |
| `grant` | A goatcore grant bundle (section 10) | 7 |

The header's suite id is bound into the authenticated data with the link id, so a sealed page cannot be moved to another link and an unknown suite is refused before any key is used. Removing a reader means sealing the next page without that reader's slot.

| Token | Derivation | Needed to |
|---|---|---|
| Fetch | HKDF-SHA256(K, `leaf fetch v1`) | Fetch the envelope, so an id seen in a log fetches nothing |
| Write | HKDF-SHA256(content key, `leaf write v1`) | Post an answer, so only someone who opened the page can answer it |
| Owner | 32 random bytes, independent | Revise, revoke, read answers, set the notice URL. A viewer cannot read other viewers' answers or change the page |

The server stores only the SHA-256 of each token, in SQLite beside files of ciphertext. Answers are sealed in the viewer under a key derived from the content key. The link id is 128 random bits, unrelated to the page digest.

### 6.2 Server behavior

The server is four routes: `PUT /l/<id>` (envelope and token hashes), `GET /l/<id>/c` (needs the fetch token), `POST /l/<id>/e` (a sealed event; needs the write token) and `GET /l/<id>/events?since=n` (needs the owner token). It serves one static viewer for every link; the viewer reads K from the fragment, fetches, decrypts and frames the page.

| Behavior | Rule |
|---|---|
| Lifetime | Default 7 days, maximum 30. A sweep runs every 30 s, and a read past `expires` is refused whether or not it has run. `revoke` deletes at once; a deleted id answers 410 and is never reused. `--burn` deletes the page after the first fetch and keeps its answers until expiry |
| Notice | `--notify <url>`: the server POSTs `{"leaf": id, "seq": n}`, signed with HMAC-SHA256 under the publisher's secret, refused by the receiver when older than 5 minutes. It carries no content; the receiver pulls and decrypts |
| Limits | 60 answers a minute per viewer, 600 per page; 30 publishes a minute; over a limit the server answers 429 or 413 with the limit in the body |

## 7. Layer 3: foremAIn's own tools as pages

Layer 3 gives three foremAIn tools a page a person acts on from a phone and an agent reads as data. Each is a source piped into a template (section 3), and each answer becomes the command foremAIn's own surfaces already run, under the same grants.

| Page | Built by | Shows | Controls become |
|---|---|---|---|
| **Work graph** | `foremain dag status --json \| foremain leaf build --data - --template dag` | The graph as a fixed-layout figure with each node's outcome, owner, staleness and ladder rung; the program forecast (P10, P50, P90) and critical path | Approve a `manual` node (`foremain dag approve`), wake, re-dispatch, escalate, note. A control the graph's grants do not allow is not drawn |
| **`foremain top`** | `foremain top --json \| foremain leaf build --data - --template top` | The terminal screen's groups in the same order, laid out for a phone; the data block is `top-snapshot.v1` exactly. `--live` revises it at most every 15 s while it is open | The phone page's actions (`docs/design.md` 11.1): answer an ask, post to the bus, start or stop a declared loop. Nothing destructive |
| **OpenTelemetry** | `foremain otel query <saved query> --json \| foremain leaf build --data - --template otel` | Agent runs, tool calls, tokens and cost by model, time waiting on people, as SVG drawn at build time | None |

The tools these pages read are written: the work graph (`docs/design.md` section 43, on open pull request #125), `foremain top --json` (section 27) and the OpenTelemetry export with its saved queries (section 26).

**Applying answers.** The keeper reads a page's events on its next pass, checks each against the graph's grants exactly as it checks a ladder step, applies it, and records it in the graph's audit log with `source: leaf:<digest>`. A `manual` approval is accepted only from a signed-in viewer who matches the node's approver (layer 6); a link holder's answer is evidence, never that person's approval.

**Pages as evidence.** A new reader, `leaf`, lets a node watch a page: an answer on it resets the node's quiet time. A new done-test, `leaf_submitted`, holds when a matching submit exists, so a decision made on a page can finish a node.

**Telemetry.** foreleaf adds four spans to the existing export (`leaf publish`, `leaf view`, `leaf answer`, `leaf action`) carrying the hashed id, sizes, the control's id and the time from publish to answer, never a value. `made_by.trace` joins the publish, the answer and the agent's next call in one trace.

## 8. Layer 4: the hosted service, zero knowledge

The hosted service gives a sealed page a link that opens anywhere, and adds accounts and an operated, abuse-handled server. It is zero knowledge on every plan: it never holds a page's content, an answer's value, or a key that opens either.

### 8.1 Hosting and guarantees

The service is the layer 2 server binary on one VM per region (EU and US at first) with S3-compatible object storage in that region, behind a CDN that caches only the static viewer. A tenant picks its region when it is created; its metadata, ciphertext, backups and audit log stay there, and nothing is replicated across regions.

| Guarantee | Mechanism | How the customer checks it |
|---|---|---|
| The service cannot read pages or answers, and holds no key | Keys only in links and on customer devices (6.1, 8.3) | Open-source viewer and CLI; a canary string published to the service appears nowhere in its storage |
| Every path by which content could reach the service is closed or an explicit release | 8.2 | One test per path in CI |
| Tenants cannot reach each other | Random ids, owner tokens, per-tenant storage prefixes, a view domain used for nothing else | Isolation tests in CI; a third-party penetration test before general availability |
| Deleted means deleted, on time | Layer 2's lifetime rules; a deletion receipt signed with the service's Ed25519 key names the date the last backup expires (30 days) | Receipts verify against the published key |
| Every action is recorded, and everything can be taken out | A hash-chained audit log with no content; `foremain leaf export` writes every page, answer, audit line and recipe, on every plan | Export and verify the chain |

The service sees ids, sizes, counts and times, account membership, and each request's address (held in memory for rate limits, cut to its /24 or /48 in the audit log). It never sees titles, page text, data, control labels, answer values, recipe payloads or connector credentials.

A service that served a modified viewer could take fragment keys, so the viewer's hash is published with each release and pinned by Subresource Integrity, and `foremain leaf open <link>` avoids the hosted viewer entirely.

### 8.2 Paths by which content could reach the service

Each such path is closed, or is a release: an action a person takes for one page, with the consequence shown before they confirm.

| Path | How it is closed | Release, when a person chooses it |
|---|---|---|
| Rendering, previews, search | Done in the browser or CLI; previews and the search index are sealed under the user's key | |
| Link unfurls, tab titles, notifications | Generic text: "foreleaf page", "New answer on a page" | A public title set on one page |
| Webhooks and integrations | Notices carry an id and `seq`; steps that read content run on the customer's runner (9.2) | A recipe step marked `release:` sends named fields to a hosted step, logged each run |
| Agents in provider web chats | The remote MCP endpoint is the customer's runner, which holds the keys | |
| Telemetry, logs, backups | No content attributes; request bodies never logged; backups hold ciphertext | |
| Support and abuse reports | No "view as user" exists; sealed content is not scanned | The customer sends support a link; a reporter ticks "include the key" for one page |
| Public pages | Off by default; a team policy can forbid them | `--public` on one page, on paying accounts: unencrypted, scanned at publish, marked public in the viewer |

### 8.3 Accounts, devices and teams

Accounts need keys that outlive one link: a new phone must open what the old one could. The hierarchy is rooted on members' devices, and the service stores each level only in wrapped form.

| Key | Made on | Wrapped to |
|---|---|---|
| Device key (X25519 and ML-KEM-768) | Each device at sign-in; it never leaves | |
| User key | The user's first device | Each of the user's device keys, and the recovery key |
| Team key (layer 6) | The team's first admin device | Each member's user key; optionally the team's own KMS |
| A page's content key and owner token | The publishing device or runner | The user key or team key: a `device` slot (6.1) |

An existing device confirms each new one by a short code and key fingerprint. The first device makes a 128-bit recovery key, shown once on a printable sheet. A personal account that loses every device and the sheet cannot be recovered by anyone, and the setup flow says so.

**Teams (layer 6)** sign in with SAML 2.0 or OIDC and provision members with SCIM 2.0; sign-in gives the service no key. An admin's device re-wraps the team key for a member's new device. Removing a member, by hand or by SCIM, deletes their wrapped copies at once and rotates the team key for new pages. A team can add its own KMS as one more wrapping of the team key, unwrapped only by the customer's devices and runners, which gives recovery with no admin device and a way to stop every new unwrap. Roles are owner, admin, member and viewer.

### 8.4 Who can view

In the first hosted release a page opens for anyone holding the full link, or the link and a passcode. Signed-in viewers, where the owner lists identities and sign-in decides access while the key still decides confidentiality, arrive with layer 6.

### 8.5 Threats

| Threat | Mitigation | What remains |
|---|---|---|
| A link leaks | Expiry by default, revoke, passcode, burn after reading | A holder of a live full link can read and answer: the link is the capability |
| A hostile page attacks the viewer | Opaque-origin sandbox, deny-all CSP, only the pinned runtime runs | Persuasion by the page's text |
| Phishing on a host that cannot read pages | Publishers are accounts with low starting quotas; `LEAF-033` refuses credential fields at `check` and again in the viewer; a bar the page cannot cover says "Made by an agent. foreleaf never asks for passwords." and carries "report" | A text-only lure asking for something in a text box |
| Abuse reported | Takedown revokes the page and suspends the account | Without a released key, action rests on account history |

## 9. Layer 5: integrations

A trigger is something that happened (an answer, a pull request opened, a schedule); an action is something to do (run an agent, revise a page, post to Slack). A recipe joins one trigger to a short list of actions.

```yaml
schema: leaf-recipe.v1
name: release-approval
on: {leaf: "release-plan/*/send"}      # an event address expression (2.3)
when: {value.approve: "change"}
do:
  - agent.run: {runner: team-buildbox, harness: claude-code, prompt_from: event, publish_result: revise}
  - slack.post: {channel: "#releases", text: "Release plan sent back for changes"}
```

A recipe has one trigger, an optional filter (equality, `in`, comparison, `exists`; no code), and at most 10 actions in order, with `{{field}}` substitution and no logic. A run retries at 10 s, 60 s and 5 min, then is marked failed; a recipe triggered by its own action is refused when saved. The recipe's owner binds actions and targets; a viewer supplies only values checked against the control's declaration.

**Where steps run.** A step that reads or writes content runs where the keys are. The customer's runner, `foremain leaf run`, on a computer or cloud account the customer controls, holds team keys through its own device key; it receives notices, pulls, decrypts, and runs connectors and agents with the customer's own credentials, which are sealed in the team vault. A hosted step touches only metadata (a page got a submit, a schedule fired) and fields a step releases by name. While a runner is offline, notices queue for 7 days.

**Connectors.** The simplest connector is the kernel's event stream: any program that reads `events --follow --json` or writes to `answer -`. A packaged connector is the same contract in a sandbox: a manifest declaring triggers, actions, their JSON Schemas, its auth and the hosts it may reach, and a WebAssembly component with no filesystem and egress only to those hosts. Connectors are signed, and a tenant pins a version and accepts each update. Any MCP server is an action source with no connector code: `mcp.call: {server, tool, args}`.

The first set: foremAIn (bus, asks, sessions), the agent runner, MCP, GitHub and Forgejo, Slack, email through the tenant's own SMTP, webhook, schedule and push. Linear, Jira and the public connector SDK follow in stage L6.

Answers and incoming events reach agents framed as untrusted input, and an `agent.run` carries the policy of its runner (`docs/design.md` 29). Connector egress goes only to declared hosts, with private address ranges refused after DNS resolution, and incoming webhooks are checked by HMAC-SHA256 within a 5-minute window.

## 10. Layer 7: a goatcore network backend

For an organization that runs a goatcore network, foreleaf can store and deliver pages on that network. goatcore is an open-source project (`github.com/usareur-af/goatcore`) <!-- no-personal: allow --> that builds private networks with workload identity, a data fabric with no central broker, payload encryption keyed per reader and federation between organizations. The backend is built after stage L6, when a customer that runs a goatcore network asks for it.

It is two kernel extension points and nothing else: a `Store` on the fabric, and a `grant` slot in the envelope.

| foreleaf | On a goatcore network |
|---|---|
| A page and its events | Fabric data at `leaf/<team>/<id>/page/<digest>` and `leaf/<team>/<id>/events/<seq>`; the event address expressions of 2.3 are fabric key expressions |
| The envelope | A `grant` slot: goatcore's grant encryption seals data once, and a key service wraps the key for each authorized reader and keeps none (`docs/design/grant-crypto-sdk.md`, v1 API frozen) |
| A team | The audience of member identities; removing a member is a new key generation, so the member opens nothing sealed after it |
| Runners; sharing between organizations | Workloads with short-lived SPIFFE identities; goatcore federation, with no third party's service in the path |
| Viewers outside the network | A gateway serves the viewer and `link`-slot envelopes over HTTPS, because a browser holds no goatcore identity |

The operator runs a whole goatcore network (mesh control plane, fabric routers, identity services, the grant key service, a gateway) where the hosted service is one binary per region. It suits organizations that already run one, or that need per-reader revocation, federation or hybrid post-quantum transport (X25519MLKEM768).

## 11. Why: the problem and the daily uses

Agents hand people Markdown files, chat transcripts and provider-specific artifacts. These read badly on a phone, cannot take an answer, and live inside one AI provider's account.

| Daily use | With foreleaf |
|---|---|
| **Approve from anywhere** | The agent opens a plan with Ship, Change and Stop and waits; the person taps on the phone; the agent continues within seconds |
| **The morning page** | One page: what merged, what is stuck, what it cost, with Wake and Reassign beside each stalled piece of work |
| **Choose between options** | Options side by side with a rank control; the agent receives `{"rank": ["b","c","a"]}` in place of prose to interpret |
| **Ask someone outside the session** | Send a link; they answer with no account at any AI provider (layer 4) |
| **Hand work from agent to agent** | The second agent runs `foremain leaf get <page> --data` and gets the data the person saw |

Users are a person running agents, an agent in any harness or a plain script, a team, and an organization that wants its pages unreadable to the host. Not in scope: a website builder, a CMS, long-lived public sites, or an app platform. A page is a message with a lifetime.

## 12. Early access

The kernel and layers 1 to 3 are open to everyone from first release. The hosted service opens through a waitlist (a GitHub sign-in) and invitations. Admission goes in waves, only while p95 publish and view latency, the abuse report queue and the runner backlog are under thresholds the maintainer sets, in this order: people who already publish pages locally, then invitations, then signup order. Each admitted account gets 3 invitations. Every hosted page reaches a viewer, and the viewer's bar carries "made with foreleaf: get your own"; a viewer who answered a page joins with that page as the referral. Pull is read from waitlist joins and the share that came from a page, weekly active publishers, the share of pages answered and week-4 retention.

## 13. Borrowed ideas

Each idea foreleaf uses exists somewhere already. The table is ideas from goatcore and foremAIn; outside prior art, read on 8 December 2026, follows it.

| Idea | Source | How foreleaf uses it | What is new here |
|---|---|---|---|
| A refusal names its reason and the exact command that fixes it | The deploy contract of goatcore's build and release CLI (ADR 1198) | Every `LEAF-` refusal prints the line and the fix (2.2) | Applied to a document format |
| One error catalogue compiled into the binary, with `explain` and a CI gate | goatcore `docs/design/error-interpretation.md`, ADR 1199 | `errors.yaml`, `foremain leaf explain`, the generated reference (2.2) | |
| No prompts, typed exit codes, one flag for JSON, on every verb | Clause C10 of the same contract | Section 1's command table | |
| The contract as tests on one fixture | The conformance suite of the same CLI (ADR 1198) | The corpus that admits other people's generators and readers (3) | The fixture is the public test of an open format |
| Generated files held by a `--check` gate | goatcore's generated build configuration; foremAIn's `cargo xtask schemas --check` | Schemas, the verb list, the error reference | One list generates the CLI, MCP and HTTP surfaces |
| Pinned digests; build once and promote the same bytes | goatcore ADR 0703 and ADR 1120 | The runtime pinned by hash; pages named by digest (2.5) | An answer names the digest it approved |
| Sealed once, a key per reader, a suite id bound into the data | goatcore grant encryption (ADR 1094, ADR 1106, `docs/design/grant-crypto-sdk.md`) | The slotted envelope (6.1) | One envelope from a link in a browser to a grant on a fabric |
| Addresses with wildcards in place of a broker's queues | goatcore's Zenoh fabric (`docs/design/zenoh-data-fabric.md`) | Event addresses and `--match` (2.3) | One expression filters a local file, a recipe and a fabric subscription |
| A person can do everything an agent can, with the same commands | goatcore's CLI and web parity matrix; ADR 1174 | `answer` from a shell; MCP tools generated from the CLI verbs (3) | |
| A seconds-long probe before any slow run | foremAIn's inchworm practice (`docs/design.md` 16, 38) | `check` before every `open` and `publish`; the kernel's 10-second exit test (2.7) | |
| Done is a test code checks, on typed records | foremAIn's work graph (`docs/design.md` 43) | `wait` ends on a validated `submit`; `leaf_submitted` finishes a node (7) | A person's tap is a record a done-test reads |
| A live view is a pure consumer with a latest-value model | goatcore's live fabric dashboard and `panoscope-core` (`docs/design/environment-health-surface.md`) | `events --state`; the `top` page reads `top-snapshot.v1` and adds no second source (7) | |

Outside prior art: Claude artifacts ([docs](https://code.claude.com/docs/en/artifacts)) <!-- no-personal: allow --> give the sandboxed origin, the strict CSP and, in "Copy as prompt", the precedent for copy-out answers. MCP Apps ([SEP-1865](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)) gives the deny-all CSP and the inner frame that talks only by `postMessage`. PrivateBin ([site](https://privatebin.info/)) <!-- no-personal: allow --> and Excalidraw share links give the key in the URL fragment, browser-side AES-GCM, expiry and burn after reading. Gradio share links give expiry by default, Observable Framework gives data frozen into the page at build time, Slack apps and Zapier give triggers and actions, and HTML data blocks give the data block. foreleaf differs from all of them in four ways: it is tied to no provider or chat host, the page is a file that needs no running process, the visible page is checked against its data, and answers are typed events any agent reads later.

## 14. Build plan

Each stage ships something usable, starts when the previous stage's exit test passes, and adds one layer.

| Stage | Builds | Exit test |
|---|---|---|
| L0 | This document; `schemas/leaf-manifest.v1.json`, `leaf-event.v1.json`; the first conformance pages | The schemas validate the examples in section 1 |
| L1 | **The kernel** (layer 0) | 2.7's scripted loop and equal digests; agents in Claude Code and Codex CLI each build a page and read its answer; one phone answer through `--phone` |
| L2 | Layer 1: `leaf mcp`, the HTTP routes, `asks raise --leaf`, `revise` | `leaf-surface --check` passes; a tap reaches a Claude Code session's next turn through asks; an open page updates within 30 s of `revise` and keeps an unsent answer |
| L3 | Layer 2: the envelope, `publish`, `serve`, tokens, expiry, revoke, burn, passcode, notices | A canary string in a published page and in an answer appears nowhere in the server's files; an id without its fragment fetches nothing (403); expiry deletes within 60 s; a revoked link answers 410 |
| L4 | Layer 3: the `dag`, `top` and `otel` templates, the `leaf` reader and `leaf_submitted`, the spans. Entry: the work graph merged to main | A wake tapped on a `dag` page reaches the silent node's session and the graph's audit log; a `leaf_submitted` node finishes on a submit; publish, answer and the agent's next call share one trace |
| L5 | Layers 4 and 5, as sections 8, 9 and 12 describe them. Entry: terms of service, privacy notice, data processing terms and abuse contact written; a load test of one region, its numbers recorded here | A person with no foremAIn install opens a link and answers, and the publisher's agent receives it; a page with a password field is refused at render; a recipe runs on a customer runner while the service's logs hold no answer value |
| L6 | Layer 6: teams, customer-held keys, signed-in viewers, Linear and Jira, the public connector SDK; a third-party penetration test | A SCIM deprovision removes access within 60 s; a team recovers a member's access through its KMS with no admin device online, and the service's logs show no unwrap |
| L7 | On a need from real use: the goatcore network backend (for a customer that runs one); attachments and a `voice` control; author script in a format version 2 sandbox | Written per part when taken up |

**Failure and rollback.** Kernel failures are exit codes: a refused page exits 1 with its fix, a timed-out `wait` exits 4 and loses nothing because answers stay in the inbox, and a stopped `open` restarts on the same inbox. A server release rolls back by redeploying the previous binary; the server keeps every runtime and viewer version, so a rollback strands no page. The hosted service's health check fails when the oldest overdue page is 5 minutes past its expiry, a canary write and read tests the object store every 60 s, and the metadata database is restored from a write-ahead log replicated in-region.

## 15. Decisions

Settled on 8 December 2026.

| Decision | Reason |
|---|---|
| foreleaf starts as a kernel: eight commands, one page format and one event format, local, with no service. Every other part is a layer that leaves the kernel unchanged | The first win ships in stage L1, and each later stage adds to something already in use |
| The kernel's contracts are the page format, the event format, the viewer messages and the `Store` trait. The CLI, MCP tools and HTTP routes are generated from one verb list | A small stable surface other people can build on; the three surfaces cannot drift |
| A page is named by the SHA-256 of its bytes, `build` is deterministic, and the data block is checked against the visible page | An answer names exactly what was approved, and one file for people and machines is a checked property |
| No author script in format version 1 and no WebAssembly in the page; the receiver validates every event in Rust | One known runtime makes the CSP a hash pin and keeps pages near 12 KiB |
| It lives in this repository as `foremain leaf` (crates `foremain-leaf`, `foremain-leaf-serve`); hosted-only code lives in a separate private repository | Reuses `foremain-serve`, the bus, asks and the release pipeline |
| The hosted service is zero knowledge; every exception is a release a person makes for one item (8.2). Integrations that touch content run on the customer's runner | A host that holds no content and no key is what makes a hosted, provider-independent service trustworthy |
| One envelope with a slot per reader | Later layers add a slot kind, never a second envelope |
| Answers on foremAIn pages become the same commands under the same grants as foremAIn's own surfaces | No second permission model |
| **Hosting:** the server binary on one VM per region (EU, US) with S3-compatible object storage, behind a CDN that caches only the static viewer | The same code as `leaf serve` |
| **First-release viewers:** link holders, with an optional passcode; signed-in viewers in stage L6 | No account system for viewers is needed |
| **Public pages:** a per-page release (`--public`) on paying accounts, scanned at publish, which a team policy can forbid | A release per page keeps zero knowledge the rule |
| **goatcore network backend:** not before stage L6, and built when a customer that runs a goatcore network asks | It costs a goatcore network to run |
| **Name:** foreleaf is the working name; the command is `foremain leaf` | crates.io, npm and GitHub had nothing of that name on 8 December 2026 |
