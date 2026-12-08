# foreleaf: pages that people and agents both read and answer

**Status:** designed, not built. This document is written; no code, schema file, server or service exists. Status words follow `docs/design.md`: **built** = code, tests, measured against the real tool; **written** = code and tests on recorded or fixture input; **designed** = decided, no code; **not built** = nothing exists. Every row below is designed unless it says otherwise. The working name is foreleaf; section 16 lists the name candidates.

foreleaf turns what an agent produces into one HTML page. A person opens it on any device and reads a page built for reading, with buttons, toggles, choices and text boxes where the agent needs an answer. The same file carries the page's facts as typed JSON, so another agent reads exactly what the person sees. Every answer goes back to the agent that made the page, through a command, an MCP tool or a webhook, whichever agent that is.

It comes in two tiers that share one page format. The **local generator** is open source and runs offline: one command makes a self-contained interactive file, and the agent reads the answers from a local inbox. The **hosted service** gives the same file a private link anyone can open over the internet and adds accounts, teams, retention control and integrations that turn page answers into agent actions. The hosted service is zero knowledge: pages, answers and keys are encrypted and held on the customer's side, and the service stores only ciphertext and routing metadata.

| Part | What it is | Tier | Status |
|---|---|---|---|
| Page format | One HTML file: a manifest, a typed data block, the visible page, declared controls and a standard runtime (section 6) | both | designed |
| `foremain leaf` | Build, check, open, read, publish, revise, revoke and follow answers, from any shell or agent (7.1) | both | designed |
| `foremain leaf mcp` | The same verbs as MCP tools, over stdio (7.1) | both | designed |
| Local inbox | Answers from a page opened on this computer or the person's private network, written to a local file the agent reads (7.4) | local | designed |
| Hosted service | Internet links, accounts, teams, zero-knowledge data control (section 8), integrations (section 9) | hosted | designed |
| goatcore network backend | The advanced tier on a goatcore network: grant-sealed pages, workload identity, federation (section 11) | option | designed |
| foremAIn pages | The work graph, `foremain top` and OpenTelemetry data as pages whose answers act on them (section 10) | both | designed; the tools they read are written (10.1) |

## 1. Problem and users

Agents hand people Markdown files, chat transcripts and provider-specific artifacts. These are hard to read on a phone, cannot take an answer, and live inside one AI provider's account, so the person who needs the output often cannot see it and the agent that needs the answer cannot get it.

| Gap | What happens today | What foreleaf does |
|---|---|---|
| Output is not built for people | A plan, a review or a status report arrives as a long Markdown file or a chat message; tables break on a phone; the decision the agent needs is buried | The agent makes a page laid out for reading, with the decision as a control where it belongs |
| Output is not built for machines | A second agent re-parses prose, or the first agent keeps a separate JSON file that drifts from what the person read | The page carries its facts as schema'd JSON inside the same file; the checker refuses a page whose visible values disagree with its data (6.3) |
| Answers do not flow back | The person replies in one provider's chat window; another agent, a script or a different provider never sees it | Controls produce typed events that any agent reads by command, MCP tool or webhook (7.4) |
| Output is held by a provider | Claude artifacts, ChatGPT widgets and AI Studio apps are stored in, shared through and readable by the provider that made them (section 3) | Any agent or script makes pages with one CLI, HTTP API or MCP server; the hosted service stores only ciphertext (8.2) |

| User | Uses foreleaf to |
|---|---|
| A person running agents | Read agent output on a phone, approve with one tap, answer in a text box, keep the pages worth keeping |
| An agent in any harness (Claude Code, Codex CLI, Gemini CLI, Antigravity, pi, Hermes, a plain script) | Make a page, wait for the answer, read another agent's page as data |
| A team | Send a page to a colleague or partner with no account at the agent's provider; route answers into Slack, GitHub and their own agents |
| A security-minded organization | Keep pages and answers unreadable to the host, in a chosen region, deleted on a schedule they can check |

Not in scope: a website builder, a CMS, hosting for long-lived public sites, or a general app platform. A leaf is a message with a lifetime.

## 2. Daily uses

These are the loops a person who runs several agents meets every day. Each one is a few minutes saved many times a day, and each one is impossible or awkward with chat windows and Markdown files.

| Loop | Today | With foreleaf |
|---|---|---|
| **Approve from anywhere.** An agent finishes a plan, a migration or a release and needs a yes before it goes on | The person goes back to the terminal or the right chat tab, reads a wall of text, types "yes" | The agent publishes the plan as a page with Ship / Change / Stop and a notes box, and waits on `leaf events --wait`. The person taps Ship on the phone in a queue; the agent continues within seconds. With foremAIn, the page rides on an ask and the answer arrives in the session's next turn (7.4) |
| **The morning page.** Overnight runs finished, failed or stalled on several computers | Read `foremain top`, scroll transcripts, check CI, add up cost | One page built from `foremain top`, the work graph and the OpenTelemetry store: what merged, what is stuck and for how long, what it cost, with Wake, Reassign and Raise buttons beside each stalled piece of work (section 10) |
| **Choose between options.** An agent has three designs, five candidate fixes, or a list of findings to triage | The options scroll by in chat; the person answers "2 but with the cache from 3" in prose the agent has to interpret | A page with each option laid out side by side, a rank control, toggles per finding and one text box. The agent receives `{"rank": ["b","c","a"], "keep": ["F3","F7"]}` |
| **Ask someone who is not in the session.** A colleague, a reviewer or a partner must answer one question | Copy the output into email or Slack, wait, paste the reply back | Send the link; they answer on the page without an account at any AI provider; the event reaches the agent like any other. A Slack connector posts the link and the answer (section 9) |
| **Hand work from agent to agent.** One agent's output is the next agent's input, possibly in another harness | The second agent re-reads prose and guesses | The second agent runs `foremain leaf get <url> --data` and gets the typed data the person also saw |

## 3. Prior art and what is new

Each idea foreleaf uses exists somewhere already; each row names where it came from. What is new is one page format that is provider-independent, encrypted in both directions, readable by machines from the same bytes people see, and wired to agents and other tools through a lean trigger and action layer.

Sources were read on 8 December 2026.

| Prior art | What it does today | What foreleaf borrows | Where foreleaf differs |
|---|---|---|---|
| **Claude artifacts** | A page published to a private claude.ai URL, shareable to an organization or by public link; runs on a sandboxed `*.claudeusercontent.com` origin under a strict CSP with no backend; results return to the session by "Copy as prompt" or comment threads Claude reads; stored on and readable by the provider ([docs](https://code.claude.com/docs/en/artifacts), [sharing](https://support.claude.com/en/articles/9547008-share-artifacts)) <!-- no-personal: allow --> | Sandboxed user-content origin and strict CSP (6.6); the copy-out answer as the no-server fallback (6.7) | Not tied to one provider; the host cannot read the content; answers arrive as typed events |
| **OpenAI Apps SDK** | Widgets in ChatGPT, served from a per-app `web-sandbox.oaiusercontent.com` origin; `window.openai` offers `callTool`, `sendFollowUpMessage`, `widgetState` and `setWidgetState`, now documented as aliases for MCP Apps; CSP declared in `_meta.ui.csp` ([docs](https://developers.openai.com/apps-sdk/build/chatgpt-ui)) <!-- no-personal: allow --> | Persisted widget state as agent input (the state fold, 6.4); the page declaring its own needs | Works outside a chat host; the page stands alone at a link |
| **MCP Apps (SEP-1865) and MCP-UI** | An MCP extension, stable as of the 2026-01-26 spec: `ui://` resources of type `text/html;profile=mcp-app`, rendered through a sandbox proxy on another origin, default CSP deny-all, talking to the host by postMessage JSON-RPC (`tools/call`, `ui/message`, `ui/update-model-context`); supported by Claude, VS Code Copilot, Goose and others; MCP-UI's `@mcp-ui/*` packages implement it ([spec](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx), [overview](https://modelcontextprotocol.io/docs/extensions/apps), [MCP-UI](https://mcpui.dev/guide/introduction)) <!-- no-personal: allow --> | Deny-all default CSP; a declared capability list; an inner frame that talks only by postMessage to a shell (6.5, 6.6). A leaf can be returned as an MCP Apps resource (7.1) | MCP Apps lives inside a host's chat for one conversation; a leaf has its own link, lifetime and return channel that any agent reads later |
| **Vercel v0** | Shares a generated chat at four levels, from people with access to anyone on the web; publishing deploys to a Vercel project URL ([sharing](https://v0.app/docs/sharing)) <!-- no-personal: allow --> | Graded sharing levels (7.6) | v0 shares an app and its prompt history; a leaf shares a message and keeps the prompt out of it |
| **Gradio and Streamlit** | Gradio share links (`<id>.gradio.live`) proxy to an app on your own machine through FRP, store no data, and expire (one docs page says one week, another 72 hours); the FRP server can be self-hosted. Streamlit reruns the script on every interaction and keeps per-session state ([Gradio sharing](https://www.gradio.app/guides/sharing-your-app), [share links](https://www.gradio.app/guides/understanding-gradio-share-links), [Streamlit state](https://docs.streamlit.io/develop/concepts/architecture/session-state)) <!-- no-personal: allow --> | Expiring links by default; interaction as the trigger for the next step | No process has to keep running on the publisher's machine; the page is a file, not a live app |
| **Observable Framework** | A static site generator for data apps; data loaders compute static snapshots at build time ([repository](https://github.com/observablehq/framework)) | Data computed before publishing and frozen into the page (6.2) | One page, not a site; the data block has a declared schema for machine readers |
| **PrivateBin** | A pastebin whose server "has zero knowledge of stored data": AES-256-GCM in the browser, key after `#` in the URL, optional expiry and burn after reading, optional discussions ([site](https://privatebin.info/)) <!-- no-personal: allow --> | The confidentiality model: key in the fragment, browser-side AES-GCM, expiry, burn after reading, a passcode mixed into the key, encrypted replies (8.2) | Replies are typed events for agents, not a comment thread |
| **Excalidraw share links** | The key travels after `#key=`; the server stores only the encrypted blob; live collaboration relays end-to-end encrypted messages through a central server ([E2E](https://plus.excalidraw.com/blog/end-to-end-encryption), [collaboration](https://plus.excalidraw.com/blog/building-excalidraw-p2p-collaboration-feature)) <!-- no-personal: allow --> | A relay that forwards sealed messages it cannot read (the event path, 7.4) | |
| **Slack apps and Zapier** | Event subscriptions and actions per app; trigger-and-action workflows across thousands of services, run by the platform with the platform holding every credential and every payload | The trigger and action model (section 9) | Agent-first: an agent run is an action and an agent's page is a trigger; actions that touch page content run where the key is, so the service never sees the payload (9.4) |
| **Val Town** | HTTP vals: a default export that takes a `Request` and returns a `Response`, served at `<name>.val.run`; the hosted service goes read-only on 10 December 2026 and is winding down ([HTTP vals](https://docs.val.town/vals/http/), [notice](https://blog.val.town/winding-down)) <!-- no-personal: allow --> | A tiny HTTP endpoint as the unit of publishing | The local tier is complete on its own, so a page outlives any one host |
| **Google AI Studio** | Apps are private by default; people they are shared with can see and fork the code; shared users' API calls count against the owner ([docs](https://aistudio.google.com/docs/aistudio-build-mode)) <!-- no-personal: allow --> | | Sharing a leaf shares the page, never source, keys or the publisher's model quota |
| **JSON-LD in HTML; HTML data blocks** | JSON-LD 1.1 section 7 embeds structured data in a `script` element of type `application/ld+json`; the HTML standard defines any non-JavaScript `script` type as a data block the browser does not process ([JSON-LD 1.1](https://www.w3.org/TR/json-ld11/#embedding-json-ld-in-html-documents), [HTML](https://html.spec.whatwg.org/multipage/scripting.html)) <!-- no-personal: allow --> | The data block mechanism (6.2) | The data block is the source the visible page is checked against, not a side annotation |

What foreleaf adds that none of these do:

1. **One artifact, two readers, checked.** The visible page and its typed data are one file, and `foremain leaf check` refuses a page whose bound visible values differ from the data block (6.3).
2. **A provider-neutral return channel.** Answers are typed, versioned events (`leaf.event.v1`) that any agent reads by CLI, MCP tool, long-poll or webhook, and that foremAIn delivers into the asking session's next turn (7.4).
3. **Encryption in both directions.** The page and every answer are sealed in the browser with keys derived from the link's fragment; the service stores and relays ciphertext and checks the right to answer with a token it cannot forge (8.2).
4. **Integrations that keep the encryption.** Triggers and actions that need page content run on the customer's side, where the key is; the service routes notices (9.4).
5. **A page that works with no server.** A saved leaf renders, exposes its data, and its controls produce a copyable answer any agent can ingest (6.7).

## 4. Requirements

| Requirement | Number | Where |
|---|---|---|
| A leaf is one self-contained HTML file | No network fetch except the declared event endpoint; at most 2 MiB (local default; hosted by plan) | 6.1, 6.6 |
| Agents read the same file people see | Data block valid against its declared JSON Schema; every bound element's text equals its data value | 6.2, 6.3 |
| One command makes a page locally | `foremain leaf build` from data and a template, or from an agent-written HTML file, offline, under 1 s for a 1 MiB page | 5, 7.1 |
| Answers reach the agent | An answer reaches `leaf events --wait` within 2 s, locally and through the hosted service | 7.4 |
| Provider independence | Same verbs by CLI, HTTP API and MCP; no provider SDK or account in the path | 7.1 |
| Zero knowledge | Link ids of 128 random bits; content and answers sealed with AES-256-GCM on the customer's side; the service holds no plaintext and no key | 8.2 |
| Ephemeral by default | Default lifetime 7 days; revoke deletes at once; expiry deletes within 60 s of the deadline | 8.8 |
| Bounded events | At most 8 KiB per event, 10,000 events per leaf, 60 events per minute per viewer | 6.4, 8.12 |
| Same format in both tiers | A page made locally publishes to the hosted service byte for byte unchanged | 5 |

## 5. Two tiers: local and hosted

The local generator does everything one person needs on their own computer and private network, with no account and no internet. The hosted service adds what only an internet-reachable, operated service can do: links that open anywhere, people other than the publisher, teams, retention and residency control, and integrations. The page format, the event format and the commands are the same in both, so a page made locally is published with one more command and no change.

| Feature | Local (open source) | Hosted | Why it sits there |
|---|---|---|---|
| Page format, checker, templates, `build`, `check`, `get`, `ingest` | yes | yes | The format is the open standard; agents everywhere must be able to make and read pages |
| All control kinds of format version 1, copy-out answers | yes | yes | Basic interaction must not depend on a service |
| `foremain leaf open`: the page on loopback with a local inbox | yes | yes | The person can answer their own agent's page with no network |
| `foremain leaf serve`: one person's pages on their private network (tailnet or LAN), sealed, expiring | yes | | The phone can reach it the same way it reaches `foremain serve` (`docs/design.md` 11.3); it refuses a public listener, because public hosting needs abuse handling an individual does not run |
| MCP server, CLI event follow, foremAIn asks delivery | yes | yes | Agents read answers the same way from either tier |
| foremAIn pages: work graph, `top`, OpenTelemetry (section 10) | yes | yes, plus sharing, refreshed on a schedule by the customer's runner | They read local records; sharing them with others needs the hosted link |
| Internet-reachable links | | yes | Needs an operated, abuse-handled service (8.13) |
| Viewers other than the publisher: passcode, signed-in viewers | passcode | yes | Sign-in needs an identity service |
| Live revisions while a page is open | private network | yes | Same mechanism; reach differs |
| Accounts, teams, roles, SSO, SCIM | | yes | Multi-person administration |
| Retention policies, residency choice, customer-held keys, audit log, deletion receipts | | yes | Guarantees an operator makes and a customer checks (section 8) |
| Integrations: triggers, actions, connectors (section 9) | webhook out, MCP tools as actions, foremAIn bus | all connectors, the runner template for the customer's cloud, hosted metadata steps, scheduled triggers | Connectors need registered OAuth apps, notice routing and scheduling; content and credentials stay on the customer's runner (9.4) |
| Remote MCP for agents in provider web chats | | yes, through the customer's runner (8.4) | Provider web chats reach only remote MCP servers; the endpoint runs on the customer's side so the keys stay there |

What the hosted service never adds: a different page format, a feature that requires the service to read content or hold a key, or a lock on reading one's own pages and answers (export is always available, 8.10).

## 6. Page format

A leaf is an ordinary HTML5 document with four marked parts: a manifest that says what the page is and what it may do, a data block with the page's facts as JSON, the visible page, and a standard runtime script. A browser shows it as a page; a machine reads the manifest and data block without running anything.

### 6.1 Layout

```html
<!DOCTYPE html>
<html lang="en" data-leaf="1">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'sha256-<runtime hash>'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'">
<title>Release plan for v0.4</title>
<script type="application/leaf-manifest+json" id="leaf-manifest">{ ... }</script>
<script type="application/leaf-data+json" id="leaf-data">{ ... }</script>
<style> ... </style>
</head>
<body>
  ... the visible page, with data-leaf-bind and data-leaf-control attributes ...
  <script id="leaf-runtime"> ... standard runtime, version 1 ... </script>
</body>
</html>
```

| Part | Rule |
|---|---|
| `data-leaf="1"` on `<html>` | The format's major version. A reader that does not know the major version reads the data block only |
| Manifest | Exactly one `script#leaf-manifest`, type `application/leaf-manifest+json`, valid against `schemas/leaf-manifest.v1.json` |
| Data block | Exactly one `script#leaf-data`, type `application/leaf-data+json`. Both are HTML data blocks, never executed. The serializer escapes `<` as `<`, so the JSON can never close the element |
| Visible page | Any HTML and CSS. No external resources: images, fonts and media are `data:` URIs |
| Runtime | One inline script, byte-identical to a released runtime version, pinned by its hash in the CSP. Authors write no script of their own in format version 1 |

Authors writing no script is the main simplification of version 1. Every interaction is a declared control the standard runtime implements (6.5), so the runtime is the only code that runs, its hash is known, and a page cannot send anything a control does not post. Pages that need their own script (live charts, small simulations) are a later format version with its own sandbox rules (stage L7).

### 6.2 Manifest and data block

The manifest describes the page; the data block holds its facts.

```json
{
  "schema": "leaf.manifest.v1",
  "id": "3q2-mQf9T0yXk1c8Vb7aZw",
  "rev": 1,
  "title": "Release plan for v0.4",
  "created": "2026-12-08T10:00:00Z",
  "expires": "2026-12-15T10:00:00Z",
  "made_by": {"tool": "codex-cli", "label": "release planning", "trace": "4bf92f3577b34da6a3ce929d0e0e4736"},
  "data_schema": {"$ref": "#/$defs/plan"},
  "$defs": {"plan": {"type": "object", "required": ["steps"], "properties": {"steps": {"type": "array"}}}},
  "capabilities": ["events", "revisions"],
  "controls": [
    {"id": "approve", "kind": "choice", "label": "Ship this plan?", "options": ["yes", "no", "change"], "required": true},
    {"id": "notes", "kind": "text", "label": "What should change?", "max_length": 2000, "show_if": {"approve": "change"}},
    {"id": "send", "kind": "submit", "controls": ["approve", "notes"]}
  ],
  "events": {"endpoint": "relative", "mode": "post"}
}
```

| Field | Meaning |
|---|---|
| `id`, `rev` | The leaf id (made at build, 128 random bits) and the revision; a revision replaces the visible page and data, and keeps the id, link and event log |
| `expires` | When the page is deleted; the server's copy of this value decides |
| `made_by` | Free labels: the tool, a short purpose, and optionally the OpenTelemetry trace id of the agent session that made it (10.3). Never an account, a person's name or a host |
| `data_schema` | A JSON Schema (2020-12) inline or under `$defs`; no remote `$ref`, so a reader needs no network |
| `capabilities` | What the page may do (6.5). Absent means none: a read-only page |
| `controls` | The declared interaction points (6.4) |
| `events` | `relative`: the server or local inbox that served the page; `none`: copy-out answers only (6.7) |

The data block is `{"schema": "<the manifest's data_schema>", "data": { ... }}`. An agent writes the data first and the page from it: `foremain leaf build --data plan.json --template plan.html` renders a template and fills the bindings, for agents that would rather not write HTML. An agent that writes its own HTML adds the manifest and data block, and `build` inserts the runtime and CSP.

### 6.3 Bindings: the check that people and machines see the same thing

Any element can carry `data-leaf-bind="<JSON pointer into data>"`. The page is saved pre-rendered: the element already holds the value as text, so the page reads correctly with scripts off and in any saved copy. `foremain leaf check` compares each bound element's text with the data value, formatted by the optional `data-leaf-format` (`text`, `number`, `date`, `percent`, `list`). A mismatch is an error, and `publish` refuses.

| Check | Result |
|---|---|
| Manifest and data block present once, parse, validate against their schemas | error when not |
| Every `data-leaf-bind` pointer resolves and its text equals the formatted value | error when not |
| Every `data-leaf-control` names a declared control, and every declared control appears once | error when not |
| Runtime matches a released version byte for byte | error when not |
| External resource references (`src`, `href` to an undeclared origin, CSS `url()` to a non-`data:` URI) | error |
| `input type=password`, `autocomplete` values for credentials or cards | error (8.13) |
| Share of the data's leaf values bound somewhere on the page | reported, never an error |

Unbound prose is allowed: an agent's explanation is text for people. The check guarantees something narrower and enforceable: wherever the page shows a fact the data holds, the two agree.

### 6.4 Interaction events

Every use of a control becomes one event: what was touched, its new value, and when. The page's state is the latest value of each control; the runtime keeps it, so a reload shows the person's answers.

```json
{
  "schema": "leaf.event.v1",
  "leaf": "3q2-mQf9T0yXk1c8Vb7aZw",
  "rev": 1,
  "client_id": "b5d0f1c2-4c1e-4d0e-9a5b-1f2e3d4c5b6a",
  "viewer": "v:7Hq2xZ",
  "at": "2026-12-08T10:04:11Z",
  "control": "approve",
  "kind": "choice",
  "value": "change"
}
```

| Field | Meaning |
|---|---|
| `client_id` | A random UUID per event, so a retried post is stored once |
| `viewer` | A random id the runtime makes once per browser per leaf; with sign-in the service adds the signed-in identity beside it (7.6). Never a device fingerprint |
| `rev` | The revision the person was looking at, so an agent can tell an answer to an old version |
| `value` | Checked against the control's kind and limits by the runtime before posting, and again by the reading CLI or MCP server after decrypting |
| `seq` | Added by the server or local inbox: a per-leaf counter, the cursor for `events --since` |

The event log is append-only per leaf. `foremain leaf state <id>` folds it: for each control, the latest event by `seq`, per viewer. A `submit` control marks a set of answers as final; an agent waiting for an answer waits for `submit` when the page has one.

| Control kind | Renders | `value` |
|---|---|---|
| `button` | A button | `true` |
| `choice` | Radio buttons, or a select above 5 options | one option |
| `multi` | Checkboxes | list of options |
| `toggle` | A switch | `true` or `false` |
| `text` | A text box, multi-line when `max_length` is over 200 | string up to `max_length` (at most 4,000) |
| `number`, `date`, `range` | The matching input | number or ISO 8601 date |
| `rank` | A reorderable list | the options in order |
| `filter` | A choice that shows only the elements marked `data-leaf-row` with a matching `data-leaf-key`; changes the view only and posts no event | none |
| `submit` | A button that sends the listed controls' current values as one event | object of control id to value |
| `voice` (stage L7) | A record button; the clip is sealed like any event, at most 60 s | an attachment reference |

Speaking an answer works from the start through the phone's own dictation into a `text` control. The `voice` kind, which sends the recording, needs attachments larger than the 8 KiB event limit and comes later.

### 6.5 Runtime and capabilities

The runtime is the only script in a leaf. It renders controls, posts events, applies `show_if` and `filter`, restores state, follows revisions, and talks to the viewer shell (6.6). It does only what the manifest's `capabilities` allow.

| Capability | Lets the runtime |
|---|---|
| `events` | Post control events to the event endpoint |
| `revisions` | Poll for a newer revision and swap the page in place, keeping unsent answers |
| `links` | Open links to listed origins (`"links": ["https://docs.example.org"]`), each after a confirmation showing the full address |
| `download` | Offer "save a copy" of the decrypted leaf and of the person's answers as a file |

The shell's "what this page can do" panel lists the capabilities in plain words: "Sends your answers to the agent that made it", "Updates itself when the agent revises it".

The runtime is HTML, CSS and JavaScript glue under 400 lines, with parsing, schema validation and Argon2id from `foremain-core` compiled to `foremain.wasm`, following the language policy in `docs/design.md` section 6. Budget for runtime plus wasm: 150 KiB before base64.

### 6.6 Sandboxing and CSP

A leaf's own CSP (6.1) forbids every network request, external resource and form submission; only the hashed runtime runs. When served, the leaf is never opened directly: a fixed viewer shell renders it inside an iframe with `sandbox="allow-scripts"` and no `allow-same-origin`, so it runs in an opaque origin with no cookies, no storage of the shell's and no network. The runtime sends events to the shell by `postMessage`; the shell checks each against the manifest's controls, seals it and posts it.

| Layer | Holds | Can reach |
|---|---|---|
| Viewer shell, `https://<view host>/l/<id>` | The fragment key, the read and write tokens (8.2), the bar (8.13) | Only `GET /l/<id>/c`, `GET /l/<id>/rev` and `POST /l/<id>/e` on its own origin |
| Leaf iframe, opaque origin | The decrypted page and runtime | Nothing but `postMessage` to the shell |

The hosted view host is a registrable domain used for nothing else, never the domain of the dashboard or API, so a hostile leaf shares no cookies or origin with anything that holds authority. Locally, `foremain leaf open` serves the same shell on `127.0.0.1` at a random port.

### 6.7 Offline and static use

A leaf works as a plain file. Opened from disk, it renders, and its manifest and data block are readable by any tool. With no event endpoint reachable, the runtime queues answers and shows "copy your answers", which puts the `leaf.event.v1` events on the clipboard as one JSON array. The person pastes them into any chat or file; `foremain leaf ingest <file|->` adds them to the agent's view of the leaf as if they had been posted. A leaf built with `"events": {"mode": "none"}` needs no server at all. Claude artifacts' "Copy as prompt" is the precedent for this path.

### 6.8 Versions

Three schemas carry versions: `leaf.manifest.v1`, the author's data schema (declared in the manifest), and `leaf.event.v1`, kept in `schemas/` with foremAIn's other schemas and generated from the Rust types by `cargo xtask schemas`. Readers accept any minor change of the same major version and ignore unknown fields. A breaking change is a new major version: `data-leaf="2"`, a new runtime and new schema names. Servers keep the runtime and shell of every major version for which a stored leaf exists, so old pages work until they expire.

## 7. Architecture

One binary does all of it on the person's side. `foremain leaf` builds, checks, opens, publishes and reads on the publisher's computer, where keys are made and kept. Answers land in a local inbox (local tier) or in the hosted service's sealed event log (hosted tier), and the same commands read both. The hosted service runs the same server code as `foremain leaf serve`, with accounts, data control and integrations around it.

```
 publisher's computer                       hosted service, or leaf serve on a private network        viewer's browser
 --------------------                       ---------------------------------------------------       ----------------
 agent -> foremain leaf build|check
       -> foremain leaf publish
          makes key K, seals the page  -- PUT /l/<id> (sealed page, hash(R), hash(W), hash(O)) -->  store blob and row
          keeps K and owner token O
          prints https://view/l/<id>#k=K  ........ link handed over by any channel ........................>  opens link
                                                                                    <-- GET /l/<id> -------  shell (static)
                                                                                    <-- GET /l/<id>/c -----  sealed page (needs R)
                                                                                                             decrypts with K
                                                                  store sealed event <-- POST /l/<id>/e ---  answer (needs W)
 agent <- foremain leaf events --wait  -- GET /l/<id>/events?since=n (needs O) --  sealed events
          decrypts with K, checks, prints JSON

 local only: foremain leaf open page.html -> shell on 127.0.0.1:<port> -> answers to ${XDG_STATE_HOME}/foremain/leaf/inbox/<id>.jsonl
```

### 7.1 Commands

`foremain leaf` is the reference client; the MCP server and the HTTP API are the same operations.

| Command | Does | Tier |
|---|---|---|
| `foremain leaf build --data <json> --template <html> [-o out.html]`, or `build <page.html>` | Renders a template with data and fills bindings; or adds runtime and CSP to an agent-written page | both |
| `foremain leaf build --from top\|dag <file>\|otel <query>` | Builds a foremAIn page (section 10) | both |
| `foremain leaf check <file.html>` | The checks in 6.3; exit 0 clean, 1 errors, with `file:line` per error | both |
| `foremain leaf open <file.html \| url> [--lan]` | Serves the page (or decrypts a link) on loopback with the local inbox and opens it; `--lan` listens on the private address `foremain serve` uses so a phone on the tailnet can answer | both |
| `foremain leaf serve` | One person's leaf server on their private network: sealed pages, events, expiry; refuses a public listener | local |
| `foremain leaf publish <file.html> [--ttl 7d] [--passcode] [--burn] [--viewer <id>]... [--to <server>] [--json]` | Check, seal, upload; prints the link. Keeps K and the owner token in `${XDG_STATE_HOME}/foremain/leaf/owned/<id>.json` (mode 0600) | both |
| `foremain leaf revise <id> <file.html>` | Publishes revision `rev+1` under the same id and key | both |
| `foremain leaf get <file \| url> [--data\|--manifest\|--html]` | Reads any leaf: a file, or a link the caller holds in full (decrypting locally) | both |
| `foremain leaf events <id> [--since <seq>] [--follow] [--wait <dur>] [--json]` | Prints decrypted, checked events from the inbox or the server; `--wait` exits after the first `submit` (exit 0) or the timeout (exit 4) | both |
| `foremain leaf state <id> [--json]` | The state fold (6.4) | both |
| `foremain leaf revoke <id>`, `list`, `ingest <file\|->`, `seal`, `unseal` | Delete now; list owned leaves; add copied-out answers; sealing for scripts | both |
| `foremain leaf mcp` | MCP over stdio: `leaf_build`, `leaf_publish`, `leaf_revise`, `leaf_get`, `leaf_events` (with `wait_seconds`), `leaf_state`, `leaf_revoke`, `leaf_list` | both |

The HTTP API is documented, so a script publishes with `curl` and a few lines of sealing code, or with `foremain leaf seal`. A leaf can also be handed to a chat host that supports MCP Apps: `leaf_publish` returns the link and, for hosts that render `ui://` resources, the decrypted leaf as a `text/html;profile=mcp-app` resource, so the person sees it inline and the link keeps working after the chat.

### 7.2 View path

The viewer opens the link. The server returns the same static shell for every leaf; the shell reads the key from the fragment, which the browser never sends to a server ([MDN](https://developer.mozilla.org/en-US/docs/Web/URI/Reference/Fragment)) <!-- no-personal: allow -->, derives the read token, fetches the sealed page, decrypts it and renders it in the sandboxed iframe (6.6). An expired or revoked id returns 410 with a page that says so.

### 7.3 Revisions: the agent answers on the page

A page is a surface for a short exchange. After reading answers, the agent can `revise` the leaf: a new page and data under the same link, such as the updated plan after the person asked for a change. A shell with the page open and the `revisions` capability long-polls `GET /l/<id>/rev` (25 s) and swaps the page in place, keeping unsent answers. The event log spans revisions; each event names the `rev` it answered. A leaf keeps its latest 10 revisions and accepts at most one revision per 15 seconds, which bounds a live page such as `top` (10.2).

### 7.4 Event path

The person's answers reach the agent by whichever route the agent can use. Every route reads the same log: the local inbox file, or the sealed log on a server.

| Route | How | Fits |
|---|---|---|
| CLI | `foremain leaf events <id> --follow` or `--wait 30m` | Any harness, any script |
| MCP | `leaf_events` with `wait_seconds`, up to the client's tool timeout | Any MCP client |
| Webhook | The server POSTs `{"leaf": id, "seq": n}` to a URL set at publish (`--notify <url>`), signed with HMAC-SHA256 under a secret the publisher set, timestamped and refused when older than 5 minutes. No content, because a sealed server has none; the receiver pulls and decrypts | Services, CI, chat bots |
| foremAIn asks | `foremain asks raise --leaf <id>` ties a leaf to an ask; when a `submit` event (or any event, with `--any`) arrives, the answer is delivered into the asking session's next turn by its `prompt.submit` hook, the path phone answers take (`docs/design.md` 11.1). The phone page shows the leaf link with the ask | foremAIn sessions in every supported harness |
| Integrations | A trigger on the event starts actions (section 9) | Hosted tier; webhooks and MCP actions locally |
| Copy-out | The person copies the answers from the page; `leaf ingest` (6.7) | No server, no network |

Delivery is at least once: a reader that stops re-reads from its last `seq`. Duplicates from browser retries are dropped by `client_id`. Events reach agents as data, framed as input from a page viewer and never as instructions from the person, as bus messages are (`docs/design.md` 14.2).

### 7.5 Storage

| Store | Local (`leaf open`, `leaf serve`) | Hosted |
|---|---|---|
| Metadata | SQLite under `${XDG_STATE_HOME}/foremain/leaf/leaf.db` | One SQLite database per region and server process to start; the move to a shared database is taken only when a load test in stage L5 shows the need |
| Pages and events | Files under `.../leaf/blobs/<id>/<rev>` and `.../leaf/events/<id>.jsonl` (the inbox) | S3-compatible object storage in the tenant's region, under the tenant's prefix |
| Owned keys | `.../leaf/owned/<id>.json`, mode 0600 | Never on the service; the team vault holds them wrapped by keys only members' devices can open (8.3) |

Every limit in section 4 bounds the load on one process: at 2 MiB per page and 10,000 events of 8 KiB, the worst single leaf is about 80 MiB, and per-account quotas bound the total.

### 7.6 Who can view

| Level | Who opens it | Tier |
|---|---|---|
| Link | Anyone holding the full link (default) | both |
| Link and passcode | Anyone holding the link and the passcode | both |
| Signed-in viewers | The service serves the sealed page only to identities the owner listed (`--viewer alice@example.org`, a team, an SSO group); encryption still applies, so sign-in decides access and the key decides confidentiality | hosted |

A `manual` approval in the work graph (10.1) is accepted from a leaf only when the event carries a signed-in identity that matches the node's approver; a link-only answer counts as evidence, never as that person's approval.

### 7.7 Failure modes and rollback

Each part that can fail has a symptom a person or agent sees, a check that detects it, and a way back. Server releases roll back by redeploying the previous binary: stored pages carry their format version and the server keeps every runtime and shell version, so a rollback never strands a page, and schemas change only by a new major version, never in place.

| Part | Failure | Symptom | Detection | Recovery |
|---|---|---|---|---|
| Expiry sweep | Stops (process down, database locked) | Expired leaves still stored | Reads refuse leaves past `expires` regardless; the health check fails when the oldest overdue leaf is over 5 minutes past due | Restart; the next sweep deletes the backlog |
| Object store | Unreachable | Publish and view fail with 503 | Canary write and read every 60 s | Fix the store; publish returns success only after the blob write, so nothing in flight is lost |
| Metadata database | Lost or corrupt | Links in that region return 503 | Startup integrity check; write-ahead log replicated to the region's object store | Restore from the log; owners' `leaf list` shows what to republish |
| Answer endpoint | Unreachable from a viewer | "not sent" on each pending answer | The runtime's failed posts | Retries at 1 s doubling to 60 s with jitter, for 10 minutes; then "copy your answers" (6.7) |
| Local inbox (`leaf open`) | The loopback server stopped while a page is open | "not sent" on the page | The runtime's failed posts | `leaf open` again restarts it on the same inbox file; queued answers post on reconnect |
| Waiting agent | `events --wait` times out | Exit 4 with the leaf id and how long it waited | Exit status | The agent re-waits, raises an ask, or revises the page; nothing is lost because answers stay in the log |
| Customer runner | Offline | Recipes do not run; the dashboard shows the runner offline and the oldest waiting notice | Runner heartbeat every 60 s | Notices queue for 7 days and deliver on return; after 7 days they are dropped and each drop is an audit line |
| Connector | A target service refuses or times out | The run is marked failed on the recipe | Step result | 3 attempts at 10 s, 60 s and 5 min, then failed; a person reruns it from the recipe |
| Shell | A served shell does not match its published hash | The page refuses to load (Subresource Integrity) | The browser | Roll back the release; `leaf open` works meanwhile |
| Revision | A `revise` fails `check` | `revise` exits 1 with the errors; the open page keeps the previous revision | Exit status | Fix and revise again |
| Keys | A member loses every device | Cannot open team or personal pages | Sign-in on a new device finds no device to approve it | Recovery sheet; team admin re-wrap; team KMS (8.3) |

## 8. Security and data control: zero knowledge

The hosted service is zero knowledge: it never holds a page's content, an answer's content, or a key that opens either. Keys are made and kept on the customer's side: in links for viewers, on members' devices for accounts and teams, and optionally in the customer's own KMS. What the service stores is ciphertext and the metadata it needs to route, bill and expire. This is the baseline of every hosted plan, not a setting.

| Guarantee | Mechanism | How the customer checks it | Section |
|---|---|---|---|
| The service cannot read pages or answers | Keys only in links and on customer devices; the service stores ciphertext | Open-source shell and CLI; `foremain leaf open` decrypts without the hosted shell; the canary test of stage L2 run against the service | 8.2 |
| The service holds no keys | A key hierarchy rooted on members' devices; the service stores only wrapped keys it cannot unwrap | Open-source key code; the device approval flow shows every new device | 8.3 |
| Every way plaintext could reach the service is closed or an explicit release | The doors table | Each door's test in CI | 8.4 |
| Tenants cannot reach each other's data | Random ids, owner tokens, per-tenant prefixes, separate view domain | Isolation tests in CI; third-party penetration test before general availability | 8.6 |
| Data stays in the chosen region | Region fixed at tenant creation; storage, backups and view host in-region | Region on every audit line; residency in the contract | 8.7 |
| Deleted means deleted, on time | Expiry sweep, revoke, signed deletion receipts, bounded backup lifetime; the service never had the key | Receipts verifiable with the service's published key | 8.8 |
| Every action is recorded | Hash-chained audit log with no content | Export and verify the chain | 8.9 |
| Everything can be taken out | Export of pages, answers, audit and recipes | `foremain leaf export` | 8.10 |
| No training on customer data | The service runs no model on customer content and cannot read it | Contract term; sections 8.2 to 8.4 | 8.4 |

### 8.1 What the service does see

Zero knowledge covers content and keys, not every fact. The service sees: leaf ids, sizes, revision counts, creation, expiry and fetch times; the number, sizes and times of answers; account and team membership; the address of each request, held in memory for rate limiting (8.12) and cut to its /24 or /48 in the audit log; billing counts. It never sees page titles, page text, data blocks, control labels, answer values, recipe payloads or connector credentials. Metadata is kept to what routing, quotas, expiry and the audit log need, and nothing else is logged.

### 8.2 Links: keys in the fragment

The publisher makes one random 256-bit key K per leaf and puts it in the link's fragment, which browsers never send to a server ([MDN](https://developer.mozilla.org/en-US/docs/Web/URI/Reference/Fragment)) <!-- no-personal: allow -->. Every other secret derives from K, except the owner token, so the full link is the whole viewer capability and the service gets only hashes of the tokens it checks.

| Value | Derivation | Held by | Use |
|---|---|---|---|
| K | 32 random bytes from the OS | Link fragment `#k=<base64url>`; the owner's state file or team vault (8.3) | Root of the values below |
| Content key | HKDF-SHA256(K, info `leaf content v1`) | Shell and CLI | AES-256-GCM over the page; 96-bit random nonce per seal; AAD = `leaf-id \|\| rev`, so a sealed page cannot be moved to another id or revision |
| Event key | HKDF-SHA256(K, info `leaf events v1`) | Shell and CLI | AES-256-GCM over each answer; AAD = `leaf-id \|\| client_id` |
| Read token R | HKDF-SHA256(K, info `leaf read v1`) | Derived; service stores SHA-256(R) | Needed to fetch the sealed page, so an id seen in a log fetches nothing |
| Write token W | HKDF-SHA256(K, info `leaf write v1`) | Derived; service stores SHA-256(W) | Needed to post an answer, so only a holder of the full link can answer |
| Owner token O | 32 random bytes, independent of K | Owner's state file or team vault; service stores SHA-256(O) | Needed to revise, revoke, read answers and set webhooks. A viewer, who has K, cannot read other viewers' answers or change the page |
| Passcode (optional) | K' = HKDF-SHA256(K \|\| Argon2id(passcode, salt = leaf id, 64 MiB, 3 passes), info `leaf passcode v1`), used in place of K | The person, given out of band | The link alone does not open the page |

Answers stay encrypted the whole way: the shell seals each answer before it leaves the browser, the service stores ciphertext, and only a holder of K decrypts.

**The service's own code.** A service that served a modified shell could take fragment keys from viewers; this is the one place a viewer trusts the hosted service at the moment of viewing. The shell is static, versioned and open source, its hash is published with each release and pinned by Subresource Integrity from the static HTML, `foremain leaf open <url>` renders any link on loopback without the hosted shell, and the local tier needs no service at all.

### 8.3 Accounts and teams: the key hierarchy

Accounts and teams need keys that outlive one link: any member's agent must read a team page's answers, and a new phone must open what the old one could. The hierarchy is rooted on members' devices; the service stores every level only in wrapped form.

| Key | Made on | Wrapped to | Stored by the service as |
|---|---|---|---|
| Device key (X25519 and ML-KEM-768 pair, hybrid) | Each device, at sign-in; never leaves it (platform keystore where there is one) | | Public key only |
| User key | The first device | Each of the user's device keys, with HPKE (RFC 9180) and a hybrid X25519 and ML-KEM-768 KEM; and the user's recovery key | Wrapped copies |
| Team key | The team's first admin device | Each member's user key | Wrapped copies |
| Leaf K and owner token O | The publishing device or runner | The team key (team leaves) or the user key | Wrapped copies: the team vault |

A new device is added by an existing one: the new device shows a short code and its public key fingerprint, an existing device of the same user confirms it and wraps the user key to it. Removing a member, by hand or by SCIM (8.11), deletes their wrapped copies at once and rotates the team key: new leaves use the new key; leaves the member could already read stay readable to anyone who kept a copy, as with any shared secret.

**Recovery without the service seeing keys.** At account creation the first device makes a recovery key (a 128-bit random value shown once as words and a QR code, as a printable recovery sheet) and wraps the user key to it. Losing every device is recovered with that sheet. On a team, an admin's device can re-wrap the team key to a member's new user key, so a member who lost both devices and sheet regains team pages, not personal ones. A personal account whose devices and sheet are all lost cannot be recovered by the service, by design; the sign-in page and the setup flow say so.

**Customer-held keys.** A team can add its own KMS (AWS KMS, Google Cloud KMS, Azure Key Vault, or a Vault or OpenBao transit engine) as one more wrapping of the team key. The unwrap is made by the customer's devices and runners with the customer's own KMS credentials, never by the service. It gives the customer a recovery path that does not depend on any one admin, an access log in their own KMS, and a kill switch: disabling the KMS key stops every new unwrap through it.

### 8.4 Doors: every way plaintext could reach the service

Each feature that would put content in front of the service is listed here, with how it is closed or turned into an explicit release by a person. A release is an action a person takes for one page or one item, with the consequence shown before they confirm; no default, policy or integration releases for them.

| Door | How it is closed | Release, when a person chooses it |
|---|---|---|
| Server-side rendering | None: the shell decrypts and renders in the browser | |
| Previews and thumbnails | Made in the owner's browser or CLI and sealed under K; the dashboard decrypts them locally | |
| Search across pages | A client-side index: the dashboard or CLI decrypts the pages it can open and builds the index locally, stored sealed under the user key | |
| Link unfurls (Slack, chat apps, mail clients fetch the URL without the fragment) | The service returns a generic card: "foreleaf page", no title | The owner sets a public title on that page (`--public-title`); the Slack connector on the customer's runner can post the decrypted title itself |
| Page title in the browser tab | Static HTML carries a generic title; the shell sets the real one after decrypting | |
| Email and push notifications | Carry no content: "New answer on a page", with the link to the dashboard | |
| Webhooks | Notices only: leaf id and `seq` (7.4) | |
| Integrations | Run where the keys are: the customer's runner or connector host (9.4) | A recipe step marked `release:` sends the named fields to a hosted step, shown on the recipe and logged each run |
| Agents in provider web chats (remote MCP) | The remote MCP endpoint is the customer's runner (`foremain leaf run --mcp-http`), reachable through their own tunnel or private network; the runner holds the keys | |
| Telemetry | No content attributes in any span (10.3); client-side error reports carry stack frames and codes, never page or answer text; no session-replay or analytics scripts in the shell or dashboard | |
| Support access | Support staff have no way to view a tenant's content; there is no "view as user" | The customer sends support a leaf link, which is a release of that page |
| Abuse scanning | Sealed content is not scanned; abuse handling rests on accounts, metadata and reports (8.13) | A reporter ticks "include the key", releasing that one page to the abuse team |
| Public pages | Off by default; a team policy can forbid them | `--public`: an unencrypted page anyone can find; the bar says so and the service treats it as public data, scanned at publish |
| Server logs, backups | Request bodies are never logged; backups hold ciphertext | |
| Billing | Counts only | |

### 8.5 What zero knowledge rules out, and what replaces it

A few conventional features need the server to read content. Each is replaced by a client-side or customer-side version, or dropped.

| Feature a conventional service offers | Here |
|---|---|
| Search across all pages on the server | Client-side index (8.4); search covers the pages that device can open |
| Server-made previews and rich unfurls | Client-made sealed previews; generic unfurls unless the owner sets a public title |
| Server-side validation of answers | The runtime validates before sending; the reading CLI validates after decrypting (6.4) |
| Hosted automation over content | The customer's runner or connector host (9.4); hosted steps only for metadata and released fields |
| Content-based abuse scanning | Account-based limits, the bar, no credential fields, reports with a released key (8.13) |
| "Forgot password" that restores data | Recovery sheet, team admin re-wrap, customer KMS (8.3); otherwise the data is lost |
| Support that can see the problem page | The customer releases the page to support by sending its link |
| Webhooks with payloads | Notice and pull |

### 8.6 Tenant isolation

Each account or team is a tenant. Leaf ids are global random values and every owner operation checks an owner token, so knowing another tenant's id gives nothing. Each tenant's ciphertext, vault and backups live under its own prefix in its region's object store, with quotas on bytes, leaves, answers and notices per tenant. The dashboard and API run on one registrable domain and the view host on another, and no request to the view host carries a session cookie. Hosted steps that handle metadata run per tenant with only that tenant's notices.

### 8.7 Data residency

A tenant chooses a region when it is created: EU or US at first. Its metadata, ciphertext, vault, backups and audit log stay in that region, and its links use that region's view host (`eu.<view domain>`). Nothing is replicated across regions. Moving regions is an export and import (8.10), never a background copy.

### 8.8 Retention and deletion

Every leaf has an expiry; teams set a default and a maximum. Deletion removes the ciphertext, every answer, the vault entry and the metadata. A sweep runs every 30 seconds; `revoke` deletes at once; and a read of a leaf past its `expires` is refused whether or not the sweep has run. The id stays as a row with `revoked-at` and nothing else for 30 days, so the link answers 410 and the id is never reused. `--burn` deletes the page after the first fetch with a valid read token, as PrivateBin's burn after reading does; answers posted from that view are kept until expiry so the agent still gets them.

Each deletion produces a **deletion receipt**: the leaf id, what was deleted, the time, and the date by which the last backup holding the ciphertext expires (backups are kept 30 days), signed with the service's Ed25519 key and appended to the tenant's audit log. The receipt matters less than it would elsewhere: the service never held the key, so a copy it failed to delete is still ciphertext it cannot open.

Failures of expiry and storage, and every other part's, are in 7.7.

### 8.9 Audit log

Every action on a tenant's data is a line in its audit log: publish, revise, view (a fetch of the sealed page: time, region, signed-in identity if any, the cut address), answer received (size and time), revoke, expire, deletion receipt, recipe run (recipe, step, where it ran, outcome), each release (8.4), member, role, device and SSO changes, and exports. No line holds content. Lines are hash-chained (each carries the SHA-256 of the previous line), exportable as JSONL, and streamable to the customer's SIEM as OpenTelemetry logs or by webhook. Default retention is one year, set per tenant.

### 8.10 Export

`foremain leaf export [--team <name>] [-o export.tar]` writes every page (decrypted locally with the keys the caller's devices hold), every answer, the audit log with its chain, and recipes. The format is the page format and JSONL, so an export opens with no foreleaf software. Export works on every plan, including after a subscription ends, for the retention period.

### 8.11 Teams: SSO, SCIM and roles

Teams sign in with SAML 2.0 or OIDC single sign-on and provision members with SCIM 2.0. Sign-in proves who a member is; it does not give the service any key, and a member's first device on a team is approved by an admin's device, which wraps the team key to it (8.3). A SCIM deprovision ends the member's sessions and deletes their device keys and wrapped copies at once, and is an audit line. Roles: owner (billing, residency, KMS), admin (members, devices, policies, recipes), member (publish and read the team's leaves) and viewer (open team leaves, answer). New members get member; roles map to SCIM groups.

### 8.12 Limits

| Limit | Local default | Hosted |
|---|---|---|
| Page size | 2 MiB | by plan |
| Answer size, answers per leaf | 8 KiB, 10,000 | same |
| Answers per minute | 60 per viewer, 600 per leaf | same |
| Publishes per minute | 30 | by plan |
| Lifetime | default 7 days, maximum 30 days | default 7 days, maximum by plan and team policy |
| Revisions | latest 10 kept, one per 15 s | same |

Over a limit, the server answers 429 or 413 with the limit in the body; the runtime shows "not sent" and keeps the answer for copy-out.

### 8.13 Threats: public links

An internet link to a page can leak, be guessed at, carry a hostile page, or be used for phishing on a host that cannot read it. Each threat below has its mitigation and what remains.

| Threat | Mitigation | Residual |
|---|---|---|
| The service reads pages or answers | Zero knowledge (8.1 to 8.4) | Pages a person released, each logged |
| A modified shell takes keys | Published, SRI-pinned shell; `leaf open`; local tier | A viewer who uses the hosted shell trusts it at the time of viewing |
| A link leaks (forwarded, pasted, in history) | Expiry by default; revoke; passcode; signed-in viewers; burn after reading | A holder of a live full link can read and answer: the link is the capability by design |
| An id leaks without the fragment (logs, referrer) | Read and write tokens derive from K; `Referrer-Policy: no-referrer` | None for content |
| A hostile leaf attacks the viewer | Opaque-origin sandbox, deny-all CSP, only the hashed runtime runs, links only to declared origins after confirmation, no forms, popups or top navigation | Social engineering by page text, below |
| Phishing or malware pages on a host that cannot read them | Publishers are accounts; new accounts start with low quotas; pages cannot have password or payment fields (refused by the checker, and by the shell on the decrypted page before rendering); no author script; daily view caps per leaf by plan; the bar | A text-only lure asking for something in a text box |
| The bar is hidden | The shell draws it outside the iframe on every hosted page: "Made by an agent and published with foreleaf. foreleaf never asks for passwords.", "what this page can do", "report"; the leaf cannot cover or restyle it | |
| Abuse reported | "Report" sends the id and, only if the reporter ticks the box, the key; takedown revokes the leaf, suspends the account and revokes all its leaves; abuse contact in `/.well-known/security.txt` | Without a released key, action rests on account history |
| Answer flooding | Write token; rate limits; caps | A link holder can fill one leaf's cap; the owner revokes |
| Weak passcode | Argon2id at 64 MiB, 3 passes; the service never sees the passcode, so guesses need the link and run offline at Argon2id cost | Short passcodes on leaked links stay guessable |
| A device is lost or stolen | Remove it from any other device; its wrapped copies are deleted and the team key rotates | What it had already decrypted |

## 9. Integrations: triggers and actions

Integrations connect page answers and outside events to agents and other tools. A trigger is something that happened (an answer on a page, a pull request opened, a schedule, an incoming webhook); an action is something to do (run or wake an agent, publish or revise a page, post to Slack, open an issue). A recipe joins one trigger to a short list of actions. The model is Slack's event subscriptions and Zapier's trigger-and-action workflows, made smaller and built around agents: running an agent is an action, an agent's page is a trigger, and every MCP server is a source of actions.

### 9.1 Recipes

A recipe is a small YAML file, versioned with the team's other configuration and validated before it is saved.

```yaml
schema: leaf-recipe.v1
name: release-approval
on:
  leaf_submit: {template: release-plan, control: approve}
when: {value: "change"}
do:
  - agent.run:
      runner: team-buildbox
      harness: claude-code
      prompt_from: event          # the answer, framed as page input
      publish_result: revise      # the agent revises the same leaf
  - slack.post:
      channel: "#releases"
      text: "Release plan sent back for changes: {{leaf.link_title}}"
```

| Part | Rule |
|---|---|
| `on` | One trigger, by connector and name |
| `when` | Optional filter on the trigger's fields: equality, `in`, numeric comparison, `exists`. No expressions or code |
| `do` | Actions in order; each sees the trigger and the previous actions' outputs. At most 10 actions; a failing action stops the recipe unless it says `continue: true` |
| Templates | `{{field}}` substitution from the trigger and outputs, escaped for the target. No logic in templates |
| Runs | Each run is an audit line (8.9). Retries: 3 attempts at 10 s, 60 s and 5 min, then the run is marked failed and shown on the recipe; nothing retries forever |

A recipe can bind an action to a page's control only as its owner wrote it: a viewer supplies values, checked against the control's schema, and never chooses the action or its target.

### 9.2 Subscriptions

Agents and pages subscribe as well as recipes. An agent subscribes with `foremain leaf events --follow --match <filter>` or the MCP tool `leaf_subscribe`, across all its leaves or a template, so one waiting agent hears every answer to every page it made. A page subscribes to a trigger through a recipe whose action is `leaf.revise`: for example, a release page that revises itself when CI finishes. Only a holder of K can revise, so that recipe runs on a runner the customer controls (9.4).

### 9.3 Connector SDK

A connector is a manifest and a WebAssembly component. The manifest declares triggers and actions with JSON Schemas for their inputs and outputs, the auth it needs (OAuth 2.0, API key, or none) and the network hosts it may reach. The component implements them against a small host interface (HTTP to declared hosts, a key-value store scoped to the tenant and connector, logging). The same component runs in a customer's runner (`foremain leaf run`) and, for connectors that need no customer secret, in a hosted metadata step, in a WASM sandbox with no filesystem and egress only to its declared hosts, which never include private address ranges. Connectors are signed; a tenant pins a connector version, and new versions take effect only when the tenant accepts them.

Any MCP server is also a connector for actions without writing one: `mcp.call: {server: <name>, tool: <tool>, args: {...}}`. The runner connects to MCP servers the tenant configured, so the long tail of tools is reachable on day one.

### 9.4 Integrations and zero knowledge

The rule: **a step that reads or writes content runs where the keys are.** The service routes notices; content moves only between the customer's own runner and the services the customer connects. Connector credentials are customer secrets and live in the same place.

| Where a step runs | What it may touch | Credentials |
|---|---|---|
| The customer's runner, `foremain leaf run`, on a computer, server or cloud account the customer controls | Everything: it holds team keys through its own device identity (8.3), receives notices, pulls and decrypts, runs connectors and agents | Sealed in the team vault, wrapped to the runner's device key; never readable by the service |
| A customer-controlled connector host: the same runner deployed into the customer's cloud account from a template the service provides | The same | The same |
| A hosted step | Metadata only (a leaf got a submit, a leaf expired, a schedule fired), and fields a recipe step releases explicitly (`release: [answer.approve]`), shown on the recipe and logged on every run | Only connectors that need no customer secret (schedule, an outgoing notice webhook) |
| An agent run | The customer's runner, with the customer's own model-provider credentials | The runner's |

When the runner is offline, notices queue on the service for 7 days and are delivered when it returns; a recipe's dashboard shows the runner as offline and the oldest waiting notice.

### 9.5 Threats: integrations

Integrations add three risks: untrusted text reaching agents, viewers reaching actions, and connectors reaching credentials and networks.

| Threat | Mitigation |
|---|---|
| Prompt injection through answers or incoming events | Answers and connector payloads reach agents framed as untrusted input, never as instructions (7.4); an `agent.run` action carries the policy of the runner it runs on (`docs/design.md` 29) |
| A viewer triggers a privileged action | Actions are bound by the recipe owner; a viewer only supplies schema-checked values (9.1) |
| Stolen connector credentials | Held only by the customer's runner, sealed in the team vault (9.4); scoped OAuth; per-connector egress allow-list; rotation from the runner; every use an audit line |
| SSRF through webhooks or connectors | Egress only to declared hosts; private, loopback and link-local ranges refused after DNS resolution |
| Webhook replay or forgery | HMAC-SHA256 with timestamp, 5-minute window, per-recipe secret |
| A malicious or compromised connector | Signed packages, pinned versions, the tenant accepts each update, sandbox with no filesystem and declared egress |
| Runaway recipes (loops, floods) | A recipe triggered by its own action is refused at validation; per-tenant run quotas; 3 retries then failure |

### 9.6 The first connectors

The first set covers where agent work starts and lands (agent runners, foremAIn, GitHub), where people already are (Slack, email, push), and generic glue for the rest (MCP, webhooks, schedules).

| Connector | Triggers | Actions | Why it is in the first set |
|---|---|---|---|
| **foremAIn** (bus, asks, sessions) | Ask answered, bus message, session stalled | Raise an ask with a leaf, post to the bus, wake a session | Agent work starts and ends here; this is the agent runner for the person's own machines |
| **Agent runner** (Claude Code, Codex CLI, Gemini CLI, pi, Hermes, via `foremain leaf run`) | Run finished | Run an agent with a prompt built from the event; publish or revise a leaf with its output | Running an agent is the action the product is built around |
| **MCP** | | Call any tool on a configured MCP server | Covers the long tail with no connector code |
| **GitHub** (and Forgejo) | Pull request opened or merged, check failed, issue labeled | Comment, open an issue, request review, add a label | Where coding agents' work lands; reviews and approvals start here |
| **Slack** | Message in a channel, reaction, slash command | Post a leaf link with buttons, post an answer | Where teams already are; the main way a page reaches people who did not ask for it |
| **Email** (the tenant's own SMTP or SES) | Reply received | Send a leaf link | Reaches people with no Slack or account at all |
| **Webhook** | Incoming signed webhook | Outgoing signed webhook | Universal glue for everything else |
| **Schedule** | Cron expression in the tenant's time zone | | Morning pages, daily digests, reminders on unanswered leaves |
| **Linear** and **Jira** | Issue created or moved | Create or update an issue from an answer | Triage pages turn into tracked work |
| **Push** (Web Push, ntfy) | | Notify a person's phone with a leaf link | Answers within seconds depend on the person seeing the page |
| **OpenTelemetry** | Alert from the customer's collector | Emit spans, metrics and logs; build a page from a saved query | Agent runs are observed here; see 10.3 |

## 10. foremAIn's own tools as pages

foremAIn already records what every agent is doing: `foremain top` shows sessions across computers, the work graph knows what work is expected and what has gone silent, and the OpenTelemetry export holds every model call and tool call. foreleaf gives each of them a page that a person reads on a phone, shares with someone, and acts on, and that an agent reads as data. Answers on those pages become the same actions foremAIn's commands take, and the pages' own events become evidence foremAIn reads.

### 10.1 The work graph

The work graph holds a program's expected work as a file of nodes, each with an owner, dependencies and a done-test checked by code, and a keeper pass reconciles it against pull requests, CI runs, relay jobs, commits and bus messages. A node with nothing produced for longer than the graph allows climbs a ladder: wake, reassign, raise (`docs/design.md` section 43 on open pull request #125: `foremain dag validate|status|reconcile|approve`, `crates/workgraph`, written). Durations per kind of work, staleness as a probability `p = survival(elapsed) / survival(elapsed - quiet)` from a log-normal model with a normal-inverse-gamma prior, and Monte Carlo forecasts of P10, P50 and P90 finish times are written on the branch `track/workgraph-bayes` (`docs/workgraph.md`). The failure catalog and the runtime priors are in open pull requests #130 and #134; the runtime canaries in #135.

`foremain leaf build --from dag <graph.yaml>` reads `status.json` (the `work-graph-status.v1` the pass writes) and makes a page:

| Page shows | From |
|---|---|
| The graph as a fixed-layout figure, each node coloured by outcome (on track, diverged, silent) with its rung | `status.json` outcomes and ladder state |
| Per ready node: owner, time since the last artifact, staleness `p`, the time it reaches the next threshold (`next_artifact_by`), probe state | the staleness and probe fields |
| Per kind: prior median and P90 against the fitted posterior's P10, P50, P90 and the number of samples | the kind's prior and history |
| Program forecast: P10, P50, P90 of the goal's finish; critical path, with each node's share of passes on it | the Monte Carlo forecast |
| Suggestions: green, approved pull requests to queue; relay jobs to take the next slot | the pass's suggestion list (43.7) |

| Control on the page | Becomes | Requires |
|---|---|---|
| Approve (per `manual` node) | `foremain dag approve <file> <node>` | A signed-in viewer matching the node's `approver` (7.6) |
| Wake | The rung-1 wake for that node now | The graph's `wake` grant |
| Re-dispatch | The rung-2 reassignment to the claim rule's choice, or to a named lane member | The `reassign` grant and `reassign: true` on the node |
| Escalate | The rung-3 raise to `escalate_to` | always allowed |
| Note | A bus message on topic `dag` naming the node | always allowed |

The answers are applied on the publisher's side, where the key is: the keeper reads the leaf's events on its next pass (or `leaf run` receives the notice), checks each against the graph's grants exactly as a ladder step would be checked, applies it, and records it in the graph's audit log with `source: leaf:<id>`. A control the grants do not allow is not drawn.

Page events are also evidence for the graph. A new reader, `leaf`, gives artifacts of kind `leaf` for nodes whose `watch.leaf` names a leaf or template: an answer on the node's page is activity, so it resets `quiet` like a comment on its pull request would. A new done-predicate kind, `leaf_submitted` (`leaf: <id or template>`, optional `control` and `value`), holds when such a submit exists; a decision a person makes on a page can then finish a node, and its time-to-answer feeds the duration history of the node's kind. Both are designed.

### 10.2 `foremain top`

`foremain top` is the terminal screen of every agent session, job and account across computers, grouped needs you, working, stalled, stopped, waiting (`docs/design.md` section 27, written); `foremain top --json` prints the same as `top-snapshot.v1` (`schemas/top-snapshot.v1.json`, written).

`foremain leaf build --from top` makes a page from that snapshot: the same groups in the same order, laid out for a phone, with the snapshot as the data block so an agent reading the page gets `top-snapshot.v1` exactly. `foremain leaf publish --from top --live` keeps it current: while the page is open (the server sees fetches of `rev`), the publisher's foremAIn revises it at most every 15 seconds (7.3).

The page's controls are the phone page's actions (`docs/design.md` 11.1): answer an ask (one tap on an offered answer or a short text), post `info` or `warn` to the bus, start or stop a declared loop; and, for a stalled session that owns a work-graph node, that node's wake (10.1). Nothing destructive is offered. Each answer is applied by the publisher's foremAIn with the same commands the phone uses and posted to the bus with `source: leaf:<id>`.

A `top` page shared as a link is a snapshot for someone who has no access to the person's computers: a teammate, a lead, a partner. It shows session titles and states; it never includes transcripts, command text or file contents, the same line `top` holds today.

### 10.3 OpenTelemetry

foremAIn exports model calls, tool calls, hook decisions, sessions and bus hops as OpenTelemetry traces and metrics to a collector the person names; only numbers, classes, identifiers and hashes leave the computer, and nothing is exported with no endpoint set (`docs/design.md` section 26, written: `foremain otel export|flush`, the saved queries, the Collector and ClickHouse recipe in `templates/observability/`).

**Pages emit telemetry.** foreleaf adds spans to the same export, through the same spool and flush, with the same rule that content never leaves:

| Span | Emitted by | Attributes |
|---|---|---|
| `leaf publish` | the publisher's CLI or MCP server | `foremain.leaf.id` (SHA-256 of the id), `foremain.leaf.rev`, `foremain.leaf.bytes`, `foremain.leaf.controls` (count), `foremain.leaf.mode` (`sealed`, `public`), the publishing session's `gen_ai.conversation.id` |
| `leaf view` | the server, exported to the tenant's endpoint (hosted) or the local spool (`leaf serve`) | id hash, rev, region, signed-in or not; never an address |
| `leaf answer` | the reading CLI, after decrypting | id hash, `foremain.leaf.control` (the control id), `foremain.leaf.control.kind`, time from publish to answer; never the value |
| `leaf action` | the runner | recipe name, connector, action, outcome, duration |

The manifest's `made_by.trace` carries the trace id of the agent session that made the page, so publish, the person's answer and the agent's next action join one trace: the time an agent waited on a person is visible beside its model and tool calls. With no OpenTelemetry endpoint set, nothing is exported. The hosted service sends a tenant's spans only to the tenant's own endpoint, and only when the tenant turns it on; the service's own monitoring counts requests and latencies per region and holds no tenant ids beyond a hash.

**Pages render telemetry.** `foremain leaf build --from otel <saved query> [--days 7]` runs one of section 26.5's saved queries against the store and makes a page: agent runs per session, tool calls by class, tokens and cost by model, time waiting on people, hook refusals. Charts are fixed-layout SVG drawn at build time; tables carry `filter` controls (6.4); the query's rows are the data block, so an agent gets the same numbers. The data on these pages is what the export already allows off the computer: numbers, classes, identifiers and hashes.

## 11. Option: the advanced tier on a goatcore network

The advanced tier could run on a goatcore network instead of, or beside, the standard hosted stack. goatcore is an open-source project (`github.com/usareur-af/goatcore`, with its architecture in `github.com/usareur-af/goatdocs`) <!-- no-personal: allow --> that builds private networks with workload identity, a brokerless data fabric, payload encryption keyed per reader, post-quantum transport, federation between organizations, and sites that keep working when cut off. It gives foreleaf stronger guarantees than a conventional service can, at the cost of running a goatcore network. This section is a designed option for the maintainer to weigh, not a commitment.

### 11.1 What goatcore provides

The parts foreleaf would use, with their status in goatcore today.

| goatcore part | What it is | Status in goatcore |
|---|---|---|
| Mesh | A WireGuard mesh with a NetBird control plane; machines join with an identity and reach only what policy allows | built |
| Workload identity | SPIFFE identities issued by SPIRE: each service and runner proves what it is with a short-lived certificate rather than a stored token | built |
| Data fabric | Zenoh publish and subscribe with no central broker, addressed by key expressions | built |
| Grant encryption | Data is sealed once under a stream key; a key service wraps that key to each authorized reader and publishes the bundle; the platform keeps no key; only members unwrap, in their own process; removing a reader is a new key generation (`docs/design/grant-crypto-sdk.md`, its v1 API frozen; P-256 today, a hybrid X25519 and ML-KEM-768 suite reserved in the wire format) | v1 API frozen, SDK in `ops/grant-crypto/sdk/` |
| Transport | Fabric links use TLS 1.3 with the X25519MLKEM768 hybrid key exchange by default, and a FIPS variant (`docs/design/zenoh-pqc-tls.md`) | built |
| Federation | Two organizations recognize each other's identity authorities; recognition grants nothing until a separate authorization does (`docs/design/federated-trust-model.md`) | built for the SPIFFE plane |
| Island mode | A site cut off from the rest keeps admitting people and serving data, and merges when the link returns (`docs/design/island-mode-multi-writer.md`) | designed |

### 11.2 How foreleaf would map onto it

Pages and answers become sealed fabric data, teams become audiences of member identities, and runners become workloads with their own identities.

| foreleaf concept | On a goatcore network |
|---|---|
| A page and its revisions | Fabric data at `leaf/<team>/<leaf-id>/page/<rev>`, sealed with grant encryption for the page's audience, stored by the goatcore network's own storage subscribers |
| Answers | Fabric data at `leaf/<team>/<leaf-id>/events/<seq>`, sealed for the publisher's audience (the team's runners and owners), so viewers cannot read each other's answers |
| A team | A goatcore release set: its members' identities are the audience every team page is wrapped to; adding or removing a member is a new generation, so removal takes effect on the next page with no shared link to revoke |
| Agent runners and connector hosts | Workloads with SPIFFE identities on the mesh, members of the audiences they serve; no stored owner token |
| Federation between organizations | goatcore federation: organization B's identity authority is recognized, and a page's audience includes named identities from B; neither organization's data passes through a third party's service |
| A self-hosted enterprise | Its own goatcore network running `foremain leaf serve` as fabric subscribers, its runners and its connectors; the hosted service is not involved |
| Disconnected sites | With island mode, a cut-off site keeps serving pages and collecting answers locally, and the logs merge on reconnect; answers are append-only with `client_id`, so merging is a union |
| Viewers outside the goatcore network | A gateway at the edge of the goatcore network serves the shell and ciphertext over HTTPS to link holders; link pages keep fragment keys (8.2), because a browser holds no goatcore identity. Members open grant-sealed pages through the goatcore client or `foremain leaf open`, which hold their identity; grant decryption in the browser is outside the SDK's v1 (its WASM build is deferred and never holds keys) |

### 11.3 Trade-offs

A goatcore network gives guarantees the standard stack cannot, and costs far more to run.

| | Standard hosted stack (sections 7 and 8) | Advanced tier on a goatcore network |
|---|---|---|
| What the operator runs | One server binary per region, SQLite, object storage | A goatcore network: mesh control plane, Zenoh routers, SPIRE, identity services, the grant key service, storage subscribers, the gateway |
| Removing a reader | Rotate the team key for new leaves; a shared link stays valid until revoked or expired | A new generation of the release set: the removed member cannot open anything sealed after it |
| Proof of who a runner is | Device key enrolled once | Short-lived workload certificate, reissued and revocable mesh-wide |
| Transport | Standard HTTPS | Hybrid post-quantum TLS on a WireGuard mesh, FIPS variant available |
| Cross-organization sharing | Links, or signed-in outside viewers on the service | Federation with no third-party service in the path |
| Cut-off operation | None; the region's service must be reachable | Island mode, when built |
| Who it suits | Individuals, small teams, most companies | Organizations that already run a goatcore network or need per-reader revocation, sovereign federation, post-quantum transport or disconnected operation |

The page format, the answer format and the commands stay the same on both. The work to support a goatcore network is one storage backend (`leaf.store: goatcore`, a fabric-backed store), one envelope option (grant-sealed pages and answers beside fragment-key ones), and runner identity from SPIFFE. Recommended path: keep the standard stack for the hosted service, and offer the goatcore network backend as the enterprise and sovereign path after stage L6, when a customer that runs a goatcore network asks for it.

## 12. Early access

The local generator is open to everyone from the first release, with no waitlist: it is how people find the product and how the format spreads. The hosted service opens through a waitlist and invitations, admitted at the pace the service can carry while every guarantee in section 8 holds.

| Part | Design |
|---|---|
| Joining the waitlist | Sign in with GitHub (one entry per account, and a filter against bots); say which agents you run; place shown |
| Admission | In waves sized by capacity: a wave goes out only while p95 publish and view latency, the abuse report queue and runner backlog are under the thresholds the maintainer sets. Order: people whose local-tier use shows in their answers (they have published pages with the CLI), then invites, then signup order |
| Invitations | Each admitted account gets 3 invitations; an invitation admits at once. More invitations follow use (pages answered by others) |
| What spreads it | Every hosted page reaches a viewer who may never have heard of foreleaf. The bar carries "made with foreleaf: get your own", which leads to the local generator and the waitlist; a viewer who answered a page joins with that page as their referral. The answered page is the demonstration |
| In the first hosted release | Internet links for local pages, unchanged; zero knowledge with the device key hierarchy and recovery sheet; passcode; phone-first viewer; answers by CLI, MCP, webhook and foremAIn asks; live revisions; foremAIn pages for the work graph, `top` and OpenTelemetry; connectors for foremAIn, agent runners, MCP, GitHub, Slack, email, webhook, schedule, push; audit log and export; EU and US regions |
| Later releases | Teams with SSO and SCIM, customer-held keys, Linear and Jira, the public connector SDK, signed-in viewers for outside people |

| Measure of pull | Read from |
|---|---|
| Waitlist joins per day, and the share that came from a page's bar | waitlist records, referral field |
| Viewer to signup: share of people who answered a page and then joined | referral field |
| Invitations sent per admitted account, and accepted | invitation records |
| Weekly active publishers; pages per publisher per week | service metrics |
| Answer rate: share of pages with at least one answer; median time from publish to answer | `leaf answer` spans and service metrics |
| Week-4 retention of admitted accounts | service metrics |
| Local-tier use: release downloads, `npx` runs, GitHub stars | release and repository statistics |

## 13. Build plan

Each stage ships something usable on its own, starts when the previous stage's exit test passes, and adds one part.

| Stage | Builds | Entry | Exit test |
|---|---|---|---|
| L0 | This document; `schemas/leaf-manifest.v1.json`, `leaf-event.v1.json`, `leaf-recipe.v1.json` | | The maintainer settles section 15 and the name |
| L1 | Local generator: `build`, `check`, `get`, `ingest`, `open` with the local inbox, every control kind but `voice`, copy-out | L0 settled | Agents in Claude Code and Codex CLI each build a page from data; `check` passes; `get --data` returns the input exactly; a person answers on a phone over the tailnet (`open --lan`) and `events --wait` returns within 2 s |
| L2 | `leaf serve` on a private network: sealed pages, read, write and owner tokens, expiry, revoke, burn, the shell; `publish`, `list`, `revoke` | L1 exit | A canary string in a published page and in an answer appears nowhere in the server's database or blobs; an id without the fragment fetches nothing (403); expiry deletes within 60 s; a revoked link answers 410 |
| L3 | Event routes: `leaf mcp`, webhooks, `asks raise --leaf`, revisions with live update, passcode | L2 exit | A tap on a page reaches a Claude Code session's next turn through asks; an open page updates within 30 s of `revise` and keeps an unsent answer |
| L4 | foremAIn pages: `--from top`, `--from dag` with its controls, the `leaf` reader and `leaf_submitted` predicate, `--from otel`, the `leaf` spans | L3 exit; the work graph merged to main | A wake tapped on a `dag` page reaches the silent node's session and appears in the graph's audit log; a `leaf_submitted` node finishes on a submit; publish, answer and the agent's next call share one trace in the store |
| L5 | Hosted early access: accounts with the device key hierarchy and recovery sheet, internet links, regions, the doors of 8.4 closed with a test each, abuse measures (8.13), audit log, export, deletion receipts, remote MCP through the customer's runner, recipes and the first connectors except Linear and Jira, `leaf run`, waitlist and invitations | L4 exit; terms of service, privacy notice, data processing terms and abuse contact written; a load test of one region's server with its numbers recorded here | A person with no foremAIn install opens a link, answers, and the publisher's agent receives it; a page with a password field is refused at render; a sealed recipe runs on a customer runner while the service's logs hold no answer value |
| L6 | Teams: team vault, SSO, SCIM, roles, customer-held keys, Linear and Jira, the public connector SDK, signed-in outside viewers; third-party penetration test | L5 in use; pull measures (section 12) read | SCIM deprovision removes a member's access within 60 s; a team recovers a member's access through its KMS with no admin device online, and the service's logs show no unwrap |
| L7 | `voice` controls and attachments, multi-viewer shared state, author script in a format version 2 sandbox; the goatcore network backend (section 11) | A need from real use; for the goatcore network backend, a customer that runs a goatcore network | Written per part when taken up |

## 14. Decisions

These are decided in this design; section 15 lists what the maintainer settles.

| Decision | Reason |
|---|---|
| The product lives in this repository as `foremain leaf`, with crates `foremain-leaf` (format, sealing, checks; compiles to wasm) and `foremain-leaf-serve` (the server). Hosted-only code (accounts, billing, abuse tooling, notice routing) lives in a separate private repository | Reuses `foremain-serve`, `foremain-core`, `foremain.wasm`, the bus, asks, the OpenTelemetry export and the release pipeline; the open core stays complete for one person |
| One page format for both tiers; a local page publishes unchanged | People can start with no account, and nothing they make is locked to the service |
| The local tier never listens on a public address | Public link hosting needs abuse handling an operator runs; a private network covers one person's devices |
| The hosted service is zero knowledge: no plaintext content, no answer values, no keys; every exception is a release a person makes for one item (8.4) | The host never holding content or keys is what makes a hosted, provider-independent service trustworthy, and it keeps breaches, subpoenas and insider access from exposing customer content |
| No author script in format version 1 | One known runtime makes the CSP a hash pin, the capability list enforceable, and credential fields refusable |
| The data block is checked against the visible page, and publishing refuses on mismatch | It makes "one artifact for people and machines" a checked property |
| Every token derives from the fragment key, except the owner token | The full link is the whole viewer capability; viewers cannot read others' answers or change the page |
| Integrations that touch content run where the keys are: the customer's runner or connector host | Zero knowledge holds for integrations, credentials included |
| Answers on foremAIn pages become the same commands and grants as foremAIn's own surfaces | No second permission model; the phone's and the work graph's limits apply unchanged |
| Answers are pulled; webhooks carry only a notice | A sealed server has no content to push, and pull with a cursor gives at-least-once delivery with no queue to run |

## 15. Open decisions for the maintainer

Each has a recommendation; the maintainer settles them at stage L0.

| Decision | Recommendation | Reason |
|---|---|---|
| Where the hosted service runs | The same server binary on one VM per region (EU, US) at a provider with S3-compatible storage in both, behind a CDN that caches only the static shell | Same code as `leaf serve`; the CDN sees only the shell and ciphertext. An edge-functions platform would need a second server implementation |
| Who can view in the first hosted release | Link holders with optional passcode; signed-in outside viewers in stage L6 | Covers sending a page to yourself and a colleague with no account system for viewers |
| Whether public (unencrypted) pages exist on the hosted service | Yes, as a per-page release (`--public`), paying accounts only, scanned at publish, forbiddable by team policy | Some pages are meant to be found; making each one a release keeps zero knowledge the rule |
| Whether to build the goatcore network backend (section 11) | Not before stage L6; build it when a customer that runs a goatcore network asks | It adds per-reader revocation, workload identity, federation and post-quantum transport, at the cost of running a goatcore network; the standard stack serves most customers |
| Name | foreleaf (section 16) | Ties to foremAIn, says "page", no conflict found |

## 16. Name candidates

Checked on 8 December 2026 against crates.io, npm, GitHub repository names and a web search for products of the same name. A `.com` that resolves is registered by someone; `.dev` was checked for DNS records.

| Name | crates.io | npm | GitHub repositories with the name | Products found | Domains |
|---|---|---|---|---|---|
| **foreleaf** (working name) | free | free | none | none | `.com` registered; `.dev` has no DNS records |
| **pageback** ("the page answers back") | free | free | 29 unrelated small repositories | none | `.com` parked at a domain marketplace; `.dev` has no DNS records |
| **foresheet** | free | free | none | none | `.com` parked at a domain marketplace |
| **replyleaf** | free | free | 1 empty repository | none | `.com` registered |
| **twofold** ("one artifact, two readers") | taken | taken | `twofold-rsc/twofold`, a React Server Components framework | that framework | conflict; listed because the word fits the idea |

The command is `foremain leaf` whatever the product is called, so the name does not block stage L1.
