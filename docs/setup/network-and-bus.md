# The private network and the bus

The private network joins your machines so they reach each other without anything listening on the internet. The bus carries short messages between agent sessions, on one machine or across several: claims on work, questions for you, status. You need both only once you have a second machine. The smallest safe setup is a tailnet (any WireGuard mesh) holding only your own devices, and the bus daemon `abusd` on each machine with mutual TLS under one certificate authority you keep. The risk is small because a bus message is accepted only from a machine whose key you added, travels only encrypted between certificates you signed, and is delivered to an agent as a report from another session, never as an instruction from you.

## What you can skip

| Piece | Skip it until |
|---|---|
| Everything here | You have one machine: sessions on one machine share the bus through files, with no daemon and no network |
| The tailnet | Never, once there are two machines |
| `abusd` | You want sessions on different machines to see each other in `foremain top` and on the bus |

## The private network

Tailscale is the simplest choice; Headscale (self-hosted Tailscale control), NetBird and plain WireGuard work the same way for foremAIn, which only needs an address it can reach on each machine.

| Step | Do | Why |
|---|---|---|
| 1 | Make the tailnet with your own account; install the client on each machine and sign in | Your machines get stable private addresses and names |
| 2 | Turn on device approval | A stolen sign-in cannot add a device silently |
| 3 | Keep the access policy to your own devices; if you add other people's devices later, give them only the ports they need | The network is the outer boundary of the bus and the telemetry collector |
| 4 | Leave key expiry on for laptops and phones; turn it off only for servers you control physically | A lost laptop drops off the network on its own |
| 5 | For the phone page: turn on HTTPS certificates in the tailnet's settings | `tailscale serve` can then publish it with a trusted certificate |

If you turn on Tailscale SSH, add a policy rule for it first: without one it refuses every SSH connection over the tailnet, including yours.

## The bus between machines

Each machine has a party (you), a machine name, an ed25519 key that signs its messages, and a TLS certificate signed by your own authority. Configuration lives in `~/.config/agent-bus/`.

| Step | On | Do |
|---|---|---|
| 1 | Every machine | Write `~/.config/agent-bus/config.yaml` with `party: <you>` (lower case) and, optionally, `machine: <name>` (default: the short host name) |
| 2 | Every machine | `abusd keygen`: creates `machine.key` if absent and prints this machine's trust entry, one line of JSON holding its public key |
| 3 | Every machine | Put every machine's trust entry, its own included, into `~/.config/agent-bus/trust.json` |
| 4 | Your main machine, once | `abusd tls ca`: creates your authority, `tls/ca.key` and `tls/ca.crt` |
| 5 | Each other machine | `abusd tls request`: makes its TLS key and `tls/machine.csr`. Copy the `.csr` (public) to the main machine |
| 6 | Main machine | `abusd tls sign machine.csr --out host-b.crt` (default 825 days); copy `host-b.crt` and `ca.crt` back |
| 7 | Each other machine | `abusd tls install host-b.crt --ca ca.crt`; on the main machine, `abusd tls request`, `sign` and `install` its own |
| 8 | Every machine | In `~/.config/agent-bus/abusd.json`: `"tls": {}`, `"buses": ["<bus>"]`, `"listen": ["tls/<this machine's tailnet address>:7448"]`, `"connect": ["tls/<each other machine>:7448"]`. Any free port works; examples use 7448 |
| 9 | Every machine | `abusd check`, then `foremain bus service install` (dry run) and `--apply`. `foremain bus status` shows each link |

Machines do not forward for each other: every pair needs a link, one side listening and the other connecting. The `bus-join` step of foremain-infra's `provision/agent-host.sh` does steps 2 to 7 for a new cloud host from your main machine.

`abusd` refuses to start without TLS. `"tls": false` turns it off, for a test on one machine only; with a `team` section it is refused, because the team link carries other people's events.

### What crosses the bus

| Crosses | Never crosses |
|---|---|
| Short messages a session or you post (each is limited to a few kilobytes) | Transcripts, prompt and reply text (`sessions.publish_text` is off) |
| Claims on tracks and issues, presence (tool, repository, track, state, times) | Files, credentials (none is sent by foremAIn; an agent that pastes one into a message has leaked it) |
| Questions for you and their answers | Anything to a machine not in `trust.json` |
| Health canaries between daemons | `cwd` and `host` on shared (team) namespaces |

## Where the secrets live

| Secret | Lives | Back up |
|---|---|---|
| `machine.key` (signing key) | `~/.config/agent-bus/` on its machine, owner-only | No: make a new one and replace the trust entry |
| `tls/machine.key` (TLS key) | Same machine, owner-only | No: request and sign a new certificate |
| `tls/ca.key` (your authority) | Your main machine only | Yes: store the file as a document in your password manager. Without it you re-sign every machine |

## Rotate and revoke

| Event | Do |
|---|---|
| A machine is lost | Remove its entry from `trust.json` on every machine (`abusd` rereads the file within a second, design 20.8; written); remove the machine from the tailnet, which also cuts its TLS links |
| A certificate nears expiry | `abusd check` warns 30 days ahead; request, sign and install a new one |
| The authority key may have leaked | `abusd tls ca` on a clean machine after moving the old `tls/ca.*` away, then re-sign and re-install every machine |

## The risk, and why it is acceptable

**What an agent can do:** post messages to your bus and read the ones posted to it; raise questions for you; claim work.

**What it cannot do:** reach a machine that is not on your tailnet; make another machine accept a message signed by a key not in its `trust.json`; post to a shared team space through the MCP tool unless you set `FOREMAIN_BUS_MCP_SHARED=1`; run a command on another machine through the bus.

**What limits it:** signatures checked against `trust.json`; mutual TLS required; messages delivered into a session are framed as reports from other sessions, not instructions from the person; every message carries the session, machine and person that sent it.

**What is left to you:** who is on your tailnet, and keeping `ca.key` on one machine.
