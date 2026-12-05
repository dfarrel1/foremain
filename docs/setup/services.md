# The services you run

A working foremAIn setup is more than the binary: up to ten long-running services sit beside it, most of them on one always-on machine. They carry the bus between computers, store telemetry, bring sessions back after a reboot, move a session to another account at a usage limit, watch for stalls, and send long jobs to rented build hosts. You need none of them on day one; the smallest safe setup is the bus daemon once you have a second machine, and the rest as each need appears. The risk stays small because every service runs as your own user, holds the one credential it needs or none, and listens on localhost or your private network only; the one service that sends work off your network sends it to hosts that hold no credential.

This page covers every service the maintainer runs, each in its own section. Each section says who sets it up, in one of three ways:

| Who sets it up | Meaning |
|---|---|
| **foremAIn** | foremAIn ships it and installs it with a command, dry run first |
| **Recipe** | foremAIn or [foremain-infra](https://github.com/dfarrel1/foremain-infra) ships the files; you run them |
| **You** | Not part of foremAIn. This page describes the shape so you can build your own |

Each runs as a systemd user unit (Linux, with `loginctl enable-linger <user>` so it runs without a login) or a launchd agent (macOS).

| Service | Runs on | Who sets it up | Credential it holds |
|---|---|---|---|
| [The bus daemon, `abusd`](#the-bus-daemon-abusd) | Every machine | foremAIn | Its machine key and TLS certificate |
| [Telemetry collector and store](#telemetry-collector-and-store) | One always-on machine, plus a flush timer on every machine | Recipe | None |
| [Sessions that survive a restart](#sessions-that-survive-a-restart) | Every machine that runs sessions | You (tmux unit), foremAIn (ledger, keeper, restore) | Optionally a read-only password-manager service-account token |
| [Account rotation at usage limits](#account-rotation-at-usage-limits) | Every machine that runs sessions | foremAIn (keeper) | The agent tools' own sign-ins |
| [Scheduled reviews and watchers](#scheduled-reviews-and-watchers) | The always-on machine | foremAIn (daily inchworm review), you (the rest) | None, except the review's agent sign-in |
| [The long-job relay and rented build hosts](#the-long-job-relay-and-rented-build-hosts) | The always-on machine, and cloud hosts | Recipe | The relay: one cloud key that can only start, stop and reach its hosts. Build hosts: none |
| [The CI runner pool](#the-ci-runner-pool) | A cloud project | Recipe | A GitHub App key, in the cloud's secret store |
| [A shared inbox folder](#a-shared-inbox-folder) | Between two machines | You | One SSH key limited to file transfer |
| [The specialist browser](#the-specialist-browser) | One machine | You | A signed-in browser profile |
| [A self-hosted forge (optional)](#a-self-hosted-forge-optional) | The always-on machine | You | An admin password in the password manager; a narrow token for agents |

## The bus daemon, `abusd`

`abusd` carries the session bus between your computers. On one machine sessions share the bus through files; `abusd` publishes those files' new lines to your other machines over Zenoh (a peer-to-peer publish and subscribe protocol) and writes what arrives into the same files. Every line is a signed envelope: an ed25519 signature by the sending machine's key, checked against `trust.json` on every receiving machine. The links run over mutual TLS between certificates your own authority signed, and the access rules the daemon generates for each Zenoh session never allow a delete, so a line once written cannot be removed by a peer.

**Who sets it up:** foremAIn. `abusd keygen`, `abusd tls ca|request|sign|install` make the keys and certificates; `foremain bus service install --apply` installs the unit. The private network is yours. Steps: [network-and-bus.md](network-and-bus.md).

| Item | Detail |
|---|---|
| Files | `~/.config/agent-bus/`: `config.yaml` (party, machine), `abusd.json` (buses, `listen`, `connect`, `tls`), `trust.json` (public keys), `machine.key`, `tls/` |
| Port | One TCP port you choose, bound to the machine's private-network address (examples use 7448). Each pair of machines needs a link: one side listens, the other connects |
| What crosses | Messages, claims, presence, questions and answers, health canaries. Never transcripts, prompt text, files or credentials |
| Health | `foremain bus status` shows each link's age; `foremain bus repair` walks the repair ladder (written) |

**Least privilege:** each machine's key signs only its own lines; a machine's certificate is good only for your own party's sessions unless you add a team link.

**Where the secrets live:** `machine.key` and `tls/machine.key` on their own machine, owner-only; your authority's `tls/ca.key` on one machine, with a copy in the password manager.

**The risk, and why it is acceptable:** a stolen machine key lets the thief post as that machine until you remove its line from `trust.json` on the other machines, which `abusd` rereads within a second. Nothing listens on a public address, an unsigned or unknown line is refused, and a message delivered into a session is framed as a report from another session, never as an instruction from you.

## Telemetry collector and store

An OpenTelemetry Collector receives spans and metrics from every machine and writes them into ClickHouse on one always-on machine; `foremain otel report` runs the saved queries against it. Every other machine sends to it from a timer.

**Who sets it up:** recipe. `templates/observability/` runs both with Docker Compose (`PRIVATE_ADDR=<private address> docker compose up -d`). The flush timer is yours to add; foremAIn ships no unit for it yet. On Linux:

```ini
# ~/.config/systemd/user/foremain-otel-flush.service
[Service]
Type=oneshot
ExecStart=%h/.local/bin/foremain otel flush

# ~/.config/systemd/user/foremain-otel-flush.timer
[Timer]
OnBootSec=2min
OnUnitActiveSec=2min
[Install]
WantedBy=timers.target
```

Then `systemctl --user enable --now foremain-otel-flush.timer`. On macOS, a launchd agent with `StartInterval` 120 runs the same command.

| Item | Detail |
|---|---|
| Ports | Collector 4318 on the private address and localhost; ClickHouse 18123 and 19000 on localhost only |
| Memory | ClickHouse capped at 7 GB in an 8 GB container; the collector at 1 GB |
| What is sent | Counts, durations, classes, identifiers, hashes. Never prompt, reply or command text, or file paths |

**Least privilege, secrets and risk:** the store holds no credential and is reachable only from your network; see [telemetry.md](telemetry.md). Anyone on your tailnet can send spans to port 4318, so the tailnet stays your own devices.

## Sessions that survive a restart

Three pieces keep agent sessions running through a logout, a closed terminal and a reboot:

| Piece | What it does | Who sets it up |
|---|---|---|
| A tmux service | A user unit that starts a tmux session (for example `work`) at boot; sessions run in its windows, so closing your terminal or SSH connection does not stop them | You (a three-line unit: `ExecStart=/usr/bin/tmux new-session -d -s work -c %h`, `Type=forking`); foremain-infra's agent-host module installs it |
| The session ledger | One JSON file per session under `~/.local/state/foremain/continuity/ledger/`, written by the session's own hooks: its folder, branch, account, terminal, role, what it was doing and its next step | foremAIn (written) |
| The keeper | `foremain sessions keeper install --apply`. With `sessions.restore_at_boot: true` it runs `foremain sessions restore` once after each boot: every ledger session that should run and does not is resumed by id, in its own folder, under its own account, coordinators first. With `sessions.checkpoint: true` it saves uncommitted work every 15 minutes to `refs/foremain/wip/<session>` without touching the branch | foremAIn (written); both settings off by default |

**Least privilege:** a restored session keeps the permission mode it had; restore never adds a skip-permissions flag. Checkpoints leave out files named like credentials (`.env`, private keys, `*.pem`, `*.tfstate` and others).

**Where the secrets live:** a resumed session that reads secrets asks your password manager again, once per process. To avoid that prompt for unattended restores, foremAIn's restore reads a read-only password-manager service-account token from `~/.config/foremain/op-service-account.token` when the file exists and only its owner can read it (mode 600). That is a token at rest in a file, so scope it to one read-only vault and give it an expiry ([secrets.md](secrets.md)); without the file, restore works and the prompts stay.

**The risk, and why it is acceptable:** a session brought back after a reboot runs unattended with whatever it ran with before. The ledger and the bus copies hold paths and names, never credentials, and a restart never closes an entry, so nothing is lost or invented.

## Account rotation at usage limits

When a session stops at its subscription's usage limit, the keeper moves it to another of your accounts with room: Escape, `/exit`, then `claude --resume <id>` under another config directory (`~/.claude-acct-<name>`), then a fixed continue message. On macOS, where every config directory shares one keychain sign-in, it asks you once to sign in to another account instead.

**Who sets it up:** foremAIn, in the keeper (written, design 31). Each account is a subscription you sign into once ([agent-accounts.md](agent-accounts.md)).

**Least privilege:** subscriptions only. No metered API key is used by default, and the keeper refuses any keystroke or text that would pick a paid option or buy usage credits.

**The risk, and why it is acceptable:** an unattended loop can use up several accounts' usage, never money. Accounts at 90 percent or more are not targets, and `foremain top` shows every session and its account.

## Scheduled reviews and watchers

Small timers on the always-on machine watch the work so a person does not have to. The rule for all of them: a watcher is a script or a timer, not a model turn, so it spends no tokens; it reports once when something changes, by a bus line or a file in an inbox folder. Inside a session, `foremain wait pr|job|bus|file` (on main after v0.1.0) waits in the shell and prints one line on a change, for the same reason.

| Timer | What it does | Model call | Who sets it up |
|---|---|---|---|
| Daily inchworm review | Reads the last 24 hours of records and names wasteful habits (long runs started to learn one fact, identical resubmissions, waiting inside turns), each with its session and measured cost, as a page and a bus line | Yes, one headless run on the account with the most room | foremAIn: `foremain review inchworm`, started by the keeper daily when `review.inchworm.at` is set (written) |
| Daily and weekly effectiveness reports | Token and time split between work and overhead, from the telemetry store's saved queries, as a Markdown file | No | You (`foremain otel report` from a timer) |
| Stall detection | Hourly read-only checks: a lead session's process gone, a clean pull request waiting with nothing merging, a queue stuck. One bus line per finding | No | You |
| GitHub status | One bus warning when GitHub Actions, pull requests, webhooks or git operations leave "operational", one all-clear when back | No | You |
| Disk and load headroom | Each machine's load, memory and disk against its cores and size; one warning to the sessions on that machine when a reading turns yellow or red, naming what is using it | No | foremAIn: the keeper posts these every 5 minutes (written, design 30.8); on main after v0.1.0, `foremain peripheral resources service install --apply` runs the same check on every computer without the keeper (written, design 30.9) |

**Least privilege:** the watchers read; none writes to a repository or a machine. The daily review's fixes come back as pull requests, never merged unattended.

**Where the secrets live:** none, except the agent sign-in the review runs under.

**The risk, and why it is acceptable:** the review is a headless model run with a turn limit (80) and a time limit (50 minutes) by default, that skips the day when every account is full.

## The long-job relay and rented build hosts

Some jobs are too big or too long for your workstation: whole builds, test suites, systems stood up in virtual machines. A relay on the always-on machine watches a queue folder; a job is a script dropped into `queue/<name>/run.sh`. The relay starts a rented cloud host, runs the script there, streams its log back to `running/<name>/run.log`, brings the result to `done/<name>/`, and stops the host when it has been idle 30 minutes.

**Who sets it up:** recipe. foremain-infra's `aws-vm-runner` module makes the hosts (hardware virtualization, Docker, the QEMU machine emulator; powered off when idle); `runner/` holds the relay, its user unit and the submit script; `aws-agent-host` and `gce-agent-host` make cloud machines for agent sessions themselves ([machines.md](machines.md)). foremain-infra status: work in progress.

| Rule | How |
|---|---|
| A build host holds no credential | The relay refuses a script holding a secret-store reference (`op://`, `bw://`), an access key, a private key, a token, or a value assigned to a secret-named variable. Jobs work on public repositories and synthetic values; a run that needs a credential runs on your own machine |
| Commits must be pushed | A job that checks out a commit on no pushed branch is refused |
| The identical script is not run twice after it failed | The relay refuses a byte-for-byte resubmission of a failed job unless a reason says what changed outside the script; a failure line that several jobs share is posted to the bus once |
| Probe first | A job whose name contains `probe` is never held and runs first, capped short. A long job (over 30 minutes, from `# inchworm-expect:` or its class's median) passes `foremain inchworm check` first: it runs when it is already approved, or when every failure since its class last passed has a named fix and a passing probe of the failing step; otherwise it is held with the probe that would answer the question. The check is written; the relay calls an interim script on the same records until it calls foremAIn |

**Least privilege:** the relay's cloud key can start, stop and open session-manager connections to its own hosts, nothing else; `aws-operator-only` denies everyone else in the account a way into the hosts.

**Where the secrets live:** the relay's key is encrypted with `systemd-creds` (`~/.config/credstore.encrypted/`) and loaded only into the relay's process (`LoadCredentialEncrypted=`); it is piped in at setup and never written as a plain file. The build hosts hold nothing.

**The risk, and why it is acceptable:** the hosts cost money while they run; they stop when idle and carry a `retire_after` date. A job can run any code on a host, and that host can reach no credential and nothing of yours but its own disk.

## The CI runner pool

For private repositories whose CI is too slow on GitHub-hosted runners, a small controller creates one Spot VM per queued GitHub Actions job and deletes it when the job ends.

**Who sets it up:** recipe: foremain-infra's `gce-runner-pool`, with a GitHub App you create (Administration read and write, Actions read, Metadata read, no webhook), installed on the pool's repositories only. Steps: [github.md](github.md#self-hosted-runners-and-the-github-app).

**The rule:** a public repository never uses self-hosted runners. A pull request from any fork runs its workflow on your runner.

**Least privilege, secrets and risk:** the App key lives in the cloud's secret store, piped in; each runner gets one single-use registration, a logs-only cloud identity, no route to private address ranges, and is deleted after its job. The controller has internal ingress only and touches only VMs with its own name prefix.

## A shared inbox folder

Two machines often need to pass files: a job script, a brief for a session, a finished report. The safe way gives one machine a folder on the other and nothing more: an SSH key on machine A that machine B accepts for file transfer only, mounted with `sshfs` as a folder (for example `~/inbox`).

**Who sets it up:** you. On the machine that holds the folder, in `/etc/ssh/sshd_config`:

```
Match User <you> Address <machine A's private address>
    ForceCommand internal-sftp -d /home/<you>/inbox
    AllowTcpForwarding no
    X11Forwarding no
```

or a dedicated key line in `authorized_keys` starting `restrict,command="internal-sftp"`. On the other machine: `sshfs <host>:inbox ~/inbox -o IdentityFile=~/.ssh/id_ed25519_inbox,reconnect`.

**Least privilege:** the key opens a file transfer session only: no shell, no port forwarding. Mount in the direction that keeps the rule of [machines.md](machines.md): your laptop mounts the workstation's folder; the workstation never gets a key to the laptop.

**The risk, and why it is acceptable:** a file dropped in the folder is data, not a command; nothing runs it until a session on the other machine reads it and decides. Never put a secret in the inbox.

## The specialist browser

A headless browser on one machine stays signed in to a subscription for image or video generation that has no API on your plan. It runs on a virtual display (`Xvfb`) as a user service, with its own profile directory and its remote-debugging port bound to `127.0.0.1`. Agents never drive it directly: they write a request file into a spool folder, a path-watching unit runs the request through a small script that drives the browser, and the result comes back as a file.

**Who sets it up:** you. foremAIn's specialist registry, which would name each such tool, its account and whether private material may be sent to it, is designed, not built (design 40; [optional.md](optional.md#specialist-tools)).

**Least privilege:** one browser profile used for nothing else, signed in to one account kept apart from the accounts you depend on; the debugging port on localhost only.

**The terms-of-service risk, stated plainly:** automating a consumer website can breach its terms, and the likely consequence is a suspended account. Read the terms first; use an account you can afford to lose; send nothing confidential.

## A self-hosted forge (optional)

A Forgejo server (a self-hosted git forge, like a small GitHub) in a container on the always-on machine serves two purposes: tests of foremAIn's forge interface against a real forge, and a private issue tracker that is not on a public service.

**Who sets it up:** you. Run the official container image with its web port bound to `127.0.0.1` (for example `-p 127.0.0.1:3000:3000`) and reach it over SSH or your private network. foremAIn's forge interface reads a Forgejo token from `FOREMAIN_FORGE_TOKEN`; its Forgejo support is partly built (design 5.2).

**Least privilege:** the admin password in your password manager, used by you only; agents get a token scoped to the repositories and permissions they need, read at the moment of use.

**The risk, and why it is acceptable:** the forge listens on localhost, so only you and your machines reach it; its data is a Docker volume you back up or throw away.
