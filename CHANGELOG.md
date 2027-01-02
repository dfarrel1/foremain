# Changelog

## Unreleased

`foremain room plan` prints this machine's planned free disk and memory for the next 24 hours: when each reaches its
floor, as likely and as early, what comes back before then, and the nodes not counted. With `room.plan: true` the keeper
plans a minute apart and logs each changed curve and each deviation to `room/plan.jsonl`; it starts, delays and ends
nothing.

`room.caches` in the user config names this machine's caches, each with the size it may grow to. A `room end` round
leases each one (`cache-<name>`, promising its size), keeps it while it is under its size, and lets it go like any other
folder once it is over.

`foremain room end` removes a folder only when its lease says it holds what can be made again (`content: remake`),
or work with `room.end_work: true`; a lease that says nothing keeps its folder. A machine first lists 100 removals every
proof allowed, with none found wrong, and removes nothing before: `foremain room wrong <lease> --why <text>` and
`room back` start the count again. The listing is in `room/listed.jsonl`.

`foremain room adopt <name>` hands a lease taken with `room take --starting` to the process that runs its work, so
the promise ends when the work does. A job sent with `foremain job run` adopts its lease from its own shell. `foremain
track start` leases the track's worktree: 5 GiB of work until its branch is merged.

A work graph may say what a kind of work or a node takes from its machine: `takes`, for disk, memory and processor, with
its peak, how it rises, what stays and when the cleanup comes (design 53.1). `foremain dag validate` checks it. Graphs
without it read as before, and nothing is planned from it yet.

`foremain waits` lists everything that stands still, for whom and how long, those past their limit first. `--keep`
writes each wait's start to a record, and the `waits` section of the user config lets the keeper do so every 3 minutes
and tell who can act: once at the limit, once at twice the limit, once at the end. Nothing is sent without `waits.tell`.

A focus lane (`foremain hunger focus`) is prompted after 3 idle minutes; it was 10.

`foremain room list` shows the largest folders below a root with size, last change and who holds each by its lease, or
`no lease`. It reads only, stops after `--seconds` (45 by default) and says what it did not count. `--json` prints the
`room-list` output (v1).

`foremain room take <name> --gib <n> --until job|branch-merged|days:<n>|keep --why <text>` makes a folder and writes its
lease: who holds it, how much it will take and what ends it (design 52.1). A lane's checkout takes a lease when the lane starts: 5 GiB until its
branch is merged; a lane without a branch keeps its folder. A lease that cannot be written is a warning.

`foremain room end --dry-run` says for each lease whether its folder could go: keep, end or stays, with every reason. It
runs `git fetch` in the lease's repository, writes no lease and removes nothing.

`foremain room end` ends the leases whose end has come, when every proof holds that nothing is lost: it puts the folder
aside, and removes it `room.grace_hours` (24) later. `foremain room back <lease>` gives it back until then. The keeper
does so once an hour. It is off until the user config says `room: {end: true}`.

The keeper of a machine says early that its disk will soon be too full: when, at the pace of the last three hours, the
free disk falls below the largest ask of the day within 90 minutes, and once more when such an ask is refused. The line
names the three largest folders without a lease. Asks are the `--gib` of `foremain room take` (design 52.9).

`foremain job run --any -- <command>` runs a command on whichever of your machines has the most room and returns its
output and exit code; `--on <machine>` names one. It sends the committed tree, or `--send <folder>`, over plain SSH, and
says why each other machine was passed over. Machines are those with the role `build` under `placement.roles`; foremAIn
need not be installed on them. A job goes on when the connection drops: `foremain job list`, `logs`, `stop` and `get`
(design 23.19).

`guard.build-placement` knows more heavy work than cargo: test suites, bundlers and app builds, video, picture and
sound work, headless browsers, Python with a model library, and searches of the whole home folder. On a computer marked
`interactive` it refuses them with the `foremain job run --any -- ...` line to use instead of an `ssh` line.
`xcodebuild` runs, with a line saying that only a Mac can do
it. `placement.light` in the user config lists commands that always pass, and an override with its reason is logged as
`guard.override` in the audit log (design 30.9).

`foremain scratch clean` lists the garbage on a computer (temp folders browsers and build tools left, finished sessions'
temp folders, unused cargo target folders, package caches, docker build cache, untagged images, unnamed volumes) and what
it keeps and why; `--apply` removes the garbage and logs each removal. Folders holding uncommitted or unpushed git work,
or in use, are never removed. With `disk.clean: on` in the user config the keeper does this when a disk runs low (design
30.10). The resource warnings now cover a `/tmp` kept in memory.

`foremain status efforts` shows a program's efforts from its efforts file (`status.efforts` in the user config),
grouped focus, open, parked and complete, by priority. Each row's status is derived from its owner lane's session, the
bus posts and the pull requests its pattern names, never from notes in the file; each shows when it last moved and
what moved it, and an open row that has not moved for an hour is marked stale. `--json` prints the `status-efforts`
output (v1). At a terminal, `foremain status` shows the board above its lines when `status.efforts` is set (design 50).

`foremain serve` shows the effort board at `/status` to a paired browser and pushes each change to the open page as a
server-sent event (`/api/status/stream`), read at most every 10 seconds; ages count up in the page and an open row
turns stale at an hour without a reload (design 50.5).

`foremain ask <question>` answers a question about an effort, a pull request, a lane or a machine from the effort
board's sources and the work graphs' last passes: status, what moved it last, the owner lane, newest pull requests and
bus posts, what it waits on, and the work graph's claim, verified or contradicted. Each fact names its source. No model
is called. `--json` prints the `effort-ask` output (v1); the `/status` page has the same ask box (design 50.5).

Each effort links to its work graph nodes, the zombie hunter's findings on its lane, what hunger proposes for it or why
it waits, and where its lanes were placed and why: on the `/status` page, in `foremain ask` and with `foremain status
efforts --links`. When `status.efforts` is set, `foremain dag status`, `hunt`, `hunger` and `lane place` name the
efforts of their items, in text and as `efforts` in `--json`; without it their output is unchanged (design 50.5).

`foremain hunt` no longer reports tmux as unread on a machine where no tmux server has run.

A malformed user config, `~/.config/foremain/config.yaml` (or under `$XDG_CONFIG_HOME`) that does not parse or cannot
be read, now has one rule. A command that reads it refuses and exits 1 with one message naming the file, the parse
error and the fix (fix the file, or move it aside to run on the defaults). `team join` and `bus service install
--apply`, which ran on the defaults, now refuse; `peripheral resources check` and `peripheral resources service` exit 1
where they exited 2; `peripheral fleet`, `fun`, `serve`, `retention`, `review inchworm`, `dag`, `status` and the
`sessions`, `top`, `lens`, `map` and `asks` commands, which already refused, print the same message. Hooks run with the
defaults and write one line naming the file and the error to `foremain.log`; their decisions, output and exit codes do
not change. The services keep running on the defaults and log the file once: the sessions keeper and `peripheral
resources watch`, which refused to start and then skipped every pass; the phone page's requests under `foremain serve`;
`sessions publish --loop`; and `abusd`, which applies no retention period from the file. `foremain serve` itself still
refuses to start, since its address and origin come from the file. `foremain doctor` reports the file in its
`config.user` check, as before.

## 0.1.0

The first release of foremAIn: one Rust binary (`foremain`, with the bus daemon `abusd`) that guards destructive
git before it runs, puts each piece of work on its own track (branch and worktree), carries messages between
sessions and computers on the bus, and shows every session in one view. It installs with `install.sh`, which checks
each archive against `SHA256SUMS`, or `cargo install --path crates/foremain --locked`; the Claude Code plugin
installs from this repository's marketplace at `v0.1.0`.

Proven: one operator running Claude Code day to day with the guards, tracks, bus, session view and skills.

Experimental, built but not yet proven in daily use:

- teams (more than one person on one bus and forge);
- the other harnesses: Codex CLI, Gemini CLI, Antigravity, pi and Hermes;
- the phone page (`foremain serve`).

Formats on disk and on the bus are versioned (`schemas/`), but in 0.x a version may change incompatibly between
releases; such a change is listed here.
