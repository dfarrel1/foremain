# End-to-end team tests

These tests show that coordination and messaging work across every dimension at once: different harnesses, different model providers, different machines, different accounts, and different owning people. Each person owns their own party (certificate authority), machines, accounts and sessions. The people are joined only by the signed team directory (design 20.4) and the team's link over mutual TLS (design 20.8).

## The scenarios

| # | Scenario | What passing means |
|---|---|---|
| 1 | A message from party A's Codex session on machine 1 reaches party B's Claude Code session on machine 2 and is acknowledged | B's prompt hook puts it in B's session context; B's ack comes back to A with `ref_id` set to the message |
| 2 | An ask routed to a person arrives on that person's queue | `asks list` shows it to the person it is for and to nobody else. A third party's answer is refused. The person's answer is delivered once, on the asking session's next prompt |
| 3 | Claims and conflict warnings cross parties | A track claimed by A is refused to B with A named. C's claim on overlapping paths warns, naming A |
| 4 | A removed teammate is refused on every daemon without a restart | After the directory change, the removed party's events are refused on every remaining daemon. Each daemon logged `ready` once |
| 5 | Delivery holds across a partition and catches up after it | While B is cut off, A and C keep exchanging events, and B's own sessions keep posting on B. Nothing crosses the cut. After it is healed, every machine holds every event exactly once, in each sender's order |
| 6 | Observability shows every hop with its party and owner | The post, each daemon's relay, the delivery into the session and the ack are spans in one trace on all three parties' machines, each with `foremain.party` and `foremain.owner`. A daemon that refuses an event shows a refused relay with its reason class. No message text is exported (design 26.1) |
| 7 | A person with no AI works alongside agent parties | Party D works by hand: provider `human`, session `human-teammate-d`, the values `fm` sets (design 32.1). D's post is delivered into B's Claude Code session with D as its writer. D takes issue 7 and A's Codex session is refused it, naming D. An ask A's session routes to D is on D's queue, and D's answer comes back on A's next prompt |

## The tiers

| Tier | Where | Machines | Harnesses and providers | Runs |
|---|---|---|---|---|
| Hermetic | `crates/foremain/tests/team_e2e.rs` | Three `abusd` processes on 127.0.0.1, each with its own HOME, authority, keys and state | Sessions are the CLI and hook calls each harness makes, tagged `codex`/openai, `claude-code`/anthropic and `pi`/ollama | Every PR (`test (linux)`); scenarios 1 to 7, one test each, named `scenario_<n>_...` after the scenario. Every link between two people runs through a TCP relay the test owns, so a partition cuts B's links while all three daemons keep running and accepting their own sessions' posts |
| Containers | `cargo xtask team-e2e containers` | Three containers on one docker network, one per person | As the hermetic tier | Every PR (`team e2e across containers`, on GitHub-hosted runners); scenarios 1, 5 and 4, named in its report. The partition is `docker network disconnect`, with posts on both sides of it |
| Live | `cargo xtask team-e2e live` | The operator's machines and a container on one of them | The real Codex CLI, Claude Code, and pi or Hermes on a local model | By hand; designed |
| Live: the pilot's drills | `cargo xtask team-e2e drills` | Two containers on one docker network, one per person, each with their own party and authority and the team link over mutual TLS, and a Forgejo in a third | The CLI commands a person runs | Every PR (`team e2e across containers`), and by hand on the build machine; the drills of design 39.11, steps 6 to 8 |

### A note on scenario 6 and TLS

With mutual TLS, a party removed from every daemon's directory is cut off at the TLS handshake: no event of theirs reaches a daemon, so none shows as a refused relay. To show a refusal as a span, scenario 6 stages a removal that one daemon has applied and another has not yet. The other daemon accepts the removed party's event, and the first one refuses it when it catches up from the second.

### The pilot's drills

The pilot (design 39.11) ends when three drills pass: member removal, credential revocation and retention. `cargo xtask team-e2e drills` runs them between two people, admin-a (party-a) and teammate-b (party-b), each in their own container, after both have heard each other over the team link.

| Drill | What it does | Passing means |
|---|---|---|
| 7a. Phone device revoked (C13) | A pairs a phone with `foremain serve pair`, the phone reads `/api/state`, then `foremain serve revoke` | The phone's next read and write are refused with 401, and the server keeps running |
| 7b. Machine revoked (C14) | B's machine leaves the directory A applies, while B stays a member; then it is put back | B's next event never reaches A; once restored, B's events reach A again |
| 7c. Forge token revoked (C15) | A Forgejo user's token lists pull requests through `foremain forge pr list`, then the token is deleted on the server | The next two calls fail, and the fix names `FOREMAIN_FORGE_TOKEN`; the token reaches the command on standard input, never in an argument |
| 8. Retention (C16) | Both machines' directories set `retention.days: 30`; every store of design 39.10 gets a line 60 days old and one a day old; `foremain retention --apply` on each | The period in force is the team's; no older line is left in any store, every newer one is kept, and each machine has one `retention.run` audit line |
| 6. Member removal (C12) | A removes B from the directory | A applies it without a restart; B's next event is refused on A; A's next event never reaches B; `foremain team status --removed party-b` lists what B sent and could have received |

Measured on 5 December 2026 on the build machine (`buildpack-deps:resolute-scm` containers, Forgejo 17.0.1), all five drills pass:

| Drill | Result | Measured |
|---|---|---|
| 7a. Phone device revoked (C13) | pass | Read and write refused with 401 within 0.1 s of the revoke, no restart |
| 7b. Machine revoked (C14) | pass | Directory applied in 0.4 s; the revoked machine's event refused; the restored machine heard again |
| 7c. Forge token revoked (C15) | pass | Both calls after the delete refused within 0.1 s, the fix naming `FOREMAIN_FORGE_TOKEN` |
| 8. Retention (C16) | pass | 30 days from the team directory on both machines; 10 store files changed; no older line left, every newer one kept; one audit line each |
| 6. Member removal (C12) | pass | Removal applied in 0.4 s; B's next event refused, A's next event not received by B; `--removed` lists 3 events sent and 2 B could have received |

### Running them

```
cargo test -p foremain --test it team_e2e::
cargo build -p foremain -p abusd
cargo xtask team-e2e containers --bin-dir target/debug --image <image with git and the build's glibc>
cargo xtask team-e2e drills --bin-dir target/debug --image <same image> --forge-image <Forgejo image>
```

The image must carry the glibc of the machine that built the binaries. CI picks `buildpack-deps:noble-scm` or `buildpack-deps:resolute-scm` by the runner's Ubuntu release, each pinned by digest in `.github/workflows/ci.yml`.

## Status

Hermetic and container tiers: written. They run on every PR. The pilot's drills: written; they run on every PR in the container job and passed on the build machine on 5 December 2026. On the build machine, all hermetic scenarios and the three container scenarios pass. Scenario 7 runs the `foremain` commands `fm` fronts, with the values `fm` sets; it runs the `fm` binary once `fm` is built. The live tier, the two-step join of a real teammate, and `foremain team` are designed. Their status lands here when they are built.
