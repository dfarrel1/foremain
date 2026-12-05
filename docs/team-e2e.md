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

### A note on scenario 6 and TLS

With mutual TLS, a party removed from every daemon's directory is cut off at the TLS handshake: no event of theirs reaches a daemon, so none shows as a refused relay. To show a refusal as a span, scenario 6 stages a removal that one daemon has applied and another has not yet. The other daemon accepts the removed party's event, and the first one refuses it when it catches up from the second.

### Running them

```
cargo test -p foremain --test team_e2e
cargo build -p foremain -p abusd
cargo xtask team-e2e containers --bin-dir target/debug --image <image with git and the build's glibc>
```

The image must carry the glibc of the machine that built the binaries. CI picks `buildpack-deps:noble-scm` or `buildpack-deps:resolute-scm` by the runner's Ubuntu release, each pinned by digest in `.github/workflows/ci.yml`.

## Status

Hermetic and container tiers: written. They run on every PR. On the build machine, all hermetic scenarios and the three container scenarios pass. Scenario 7 runs the `foremain` commands `fm` fronts, with the values `fm` sets; it runs the `fm` binary once `fm` is built. The live tier, the two-step join of a real teammate, and `foremain team` are designed. Their status lands here when they are built.
