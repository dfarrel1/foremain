# Optional pieces

Four pieces that most people add later, or never: the phone page, specialist AI tools for work that is not code, a desired-state repository that keeps several machines alike, and team mode.

## The phone page

The phone page lets you see every session on every machine and answer agents' questions from your phone, without opening anything to the internet. One machine runs `foremain serve`; your phone opens it over your tailnet with a certificate it trusts and installs it on its home screen. Pair the phone once with a code that works for five minutes; revoke it with one command. The risk is small because the page can do nothing destructive: it answers questions, posts to the bus and starts or stops loops you already wrote, and every action is logged with the device that made it.

Status: written (design 11); not yet tested on a real phone.

| Step | Do |
|---|---|
| 1 | Put your phone on your tailnet and turn on the tailnet's HTTPS certificates ([network-and-bus.md](network-and-bus.md)) |
| 2 | On the always-on machine: `foremain serve`. It listens on loopback and prints the `tailscale serve --bg <port>` line that publishes it to your tailnet over HTTPS |
| 3 | `foremain serve pair --name <phone>` prints a QR code with a one-time code valid for 5 minutes. Scan it; the phone keeps its own device key, and the server stores only its hash |
| 4 | Optional: `foremain serve service install --apply` keeps it running |
| 5 | Optional: notifications of new questions by Web Push (`serve.push.web: true`) or ntfy (`serve.push.ntfy.url`); off by default, and the question text is left out unless you set `notify.include_text: true` |

Without a tailnet, a reverse proxy with a certificate for a private name, or a private certificate authority installed on the phone, also work (design 11.3). `serve` refuses a public or wildcard listen address and never serves plain HTTP beyond loopback.

| Can | Cannot |
|---|---|
| Answer and dismiss questions; post to the bus; start or stop a loop you already wrote, within its budget | Run a shell; merge, push, delete, reap, release; install adapters; change config or edit a loop's program |

Lost phone: `foremain serve revoke <phone>`, and remove it from the tailnet. Every phone action is in `${XDG_STATE_HOME}/foremain/serve/actions.log` and on the bus as `phone:<device>`.

## Specialist tools

Some work is not code: illustrations, video, narration. Coding agents do it badly, and AI tools built for it do it well. Often the best of those tools comes with a consumer subscription you already have, used through its website. The pattern: one machine keeps a browser signed in to that subscription, a small script drives the browser, and agents call the script and get files back. The risk to weigh is the provider's terms of service, not a credential: many consumer subscriptions forbid automated use of their website, and the provider can suspend the account.

Status: a registry of specialist tools in foremAIn (`foremain specialist run`, each entry naming what it makes, the command that reaches it, the account it spends, its cost unit, and whether private material may be sent to it) is designed, not built (design 40). Until it exists, the script is your own.

| Choice | Do |
|---|---|
| Where | One machine, one browser profile used for nothing else, signed in to the one account |
| How agents reach it | A command that takes a prompt and returns a file path; the browser session never leaves that machine |
| Pace | One request at a time at a person's pace; no parallel floods |
| What may be sent | Nothing private or confidential unless the provider's terms for that plan allow it; mark each specialist private or not |
| The safer route | Where the provider offers an official API under terms that allow automation, prefer it, at the price of metered billing |

**The terms-of-service risk, stated plainly:** driving a consumer website with a script may breach its terms. The likely consequence is a suspended account, the subscription lost. Use an account you can afford to lose, keep it apart from accounts you depend on, and read the terms before you start.

## A desired-state repository

With several machines, keeping their foremAIn settings alike by hand drifts. A desired-state repository is a git repository you own that holds the settings every machine should have (team directory, bus spaces, adapters per machine group, policies, scan rules), never secret values. Each machine pulls it, applies a change only if every commit is signed by a key you listed, and reports drift. Nothing is pushed to machines.

Status: `foremain converge` verifies and stages entries (built); applying the team directory is written; appliers for the other entry kinds are designed (design 22).

| Step | Do |
|---|---|
| 1 | Make a private repository; sign every commit ([github.md](github.md)) |
| 2 | On each machine: `foremain converge init --signers <allowed_signers file> <repository URL>`, with a signers file you carry yourself, not one fetched from the repository |
| 3 | `foremain converge` shows the plan; `foremain converge --apply` applies it. A periodic keeper for this is designed, not built: run it from your own timer if you want it on a schedule |

The risk: a commit that changes what machines run. The limit: a commit not signed by a listed key refuses the whole update, so push access to the repository alone changes no machine.

## Team mode

Team mode lets several people, each with their own machines and agents, see each other's claims and route questions to each other on a shared bus space. Each person keeps their own certificate authority; a teammate's machines are trusted only for the team space, never for your own. A small team (up to 8 people, a designed limit not yet measured) needs no servers, only a tailnet the team shares.

Status: the team directory, `foremain team create`, `invite`, `join`, `admit`, `remove` and `status`, and reloading trust without a restart are written; the rest is designed (design 20). Measured end to end on real machines: not yet.

Before a second person joins, set up a separate work environment per person and the team's organization: [team.md](team.md).

What crosses between people: claims, presence, questions routed to someone and their answers, posts to the team space. Never prompt text, transcripts, working directories, host names or credentials. Removing a person is a signed change to the team directory that every member's daemon applies without a restart; what they already received stays with them.
