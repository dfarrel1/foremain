# Machines

The machines are the computers your agents run on. foremAIn runs the same way on each, and one machine is enough: the laptop you already use. A second machine matters once you want sessions to keep working while your laptop is closed or away. The rule that keeps more machines safe is that access flows outward from you and never back: your laptop can reach your other machines, and no machine can reach your laptop. Each machine gets its own keys, so losing one means revoking one, not starting over.

## What you can skip

| Stage | Machines | Skip it until |
|---|---|---|
| 1. One machine | Your laptop | Never: this is the start |
| 2. An always-on workstation | A desktop or small server at home or in the office, Linux or macOS | Sessions must run overnight or with the laptop shut |
| 3. Cloud hosts | One or more rented machines | The workstation is full, or you need a machine type you do not own. They cost money every hour they run |

## Stage 2: an always-on workstation

| Step | Do | Why |
|---|---|---|
| 1 | Install the OS; make one user account for yourself. Turn on disk encryption | The agents run as you; nobody else needs an account |
| 2 | On the laptop: `ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519_<workstation>`; put the `.pub` in the workstation's `~/.ssh/authorized_keys`. Set `PasswordAuthentication no` in the workstation's `sshd_config` | One key per destination, revocable alone; no password to guess |
| 3 | Join both machines to your private network ([network-and-bus.md](network-and-bus.md)) and reach the workstation only through it | Nothing listens on the internet |
| 4 | Install foremAIn and your agent tools on the workstation; run `foremain doctor` there | Same as day one |
| 5 | Sign in to the agent tools on the workstation itself ([agent-accounts.md](agent-accounts.md)) | A sign-in made on the machine is its own; a copied one shares a refresh token with the source machine, so signing out on one signs out both |
| 6 | Give the workstation its own GitHub token and its own commit-signing key ([github.md](github.md)) | Revoke the workstation without touching the laptop |
| 7 | Run sessions inside tmux started by the init system: a systemd user unit with `loginctl enable-linger <user>` on Linux, a launchd agent on macOS | Sessions survive your logout and a reboot restarts them |
| 8 | Optional: `foremain sessions keeper install` (dry run), then with `--apply` | Restarts and resumes sessions after a reboot or a usage limit |

## Stage 3: cloud hosts

The public repository [foremain-infra](https://github.com/dfarrel1/foremain-infra) holds Terraform modules for this. Status: work in progress; its example roots validate and are not applied as written. Keep your real values (account ids, regions, the operator principal, state backend) in a private repository that calls the modules at a pinned commit.

| Module | Makes | Access rule |
|---|---|---|
| `aws-agent-host`, `gce-agent-host` | A machine for long-running agent sessions: your user, a tmux session from boot, the bus unit, a tailnet client not yet signed in | No inbound firewall rule. Shell only through the cloud's session manager or the tailnet. `aws-operator-only` denies sessions, commands, SSH keys, snapshots and images to every principal in the cloud account except you |
| `aws-vm-runner` | Machines with hardware virtualization (KVM) for long builds and VM stand-ups, fed from a queue, powered off when idle | The relay refuses a job script that carries a credential |
| `gce-runner-pool` | One Spot VM per queued GitHub Actions job, deleted when the job ends ([github.md](github.md)) | Logs-only identity, no route to private ranges |

After `terraform apply`, finish an agent host from your laptop with `provision/agent-host.sh`: `tools` copies the agent tools from a reference machine, `signins` streams signed-in account folders host to host without printing them, `bus-join` makes the host's bus key and certificate and adds it to every machine's trust list, and `check` prints one line per fact. Set `retire_after` so you know when to delete the host, and put a budget alert on the cloud account.

## What never gets access to what

| From | To | Allowed |
|---|---|---|
| Your laptop | Workstation, cloud hosts | SSH over the private network, with one key per destination |
| Workstation or cloud host | Your laptop | Never. No other machine's key is in the laptop's `authorized_keys`; leave the laptop's SSH server off |
| Workstation | Cloud hosts | Only if you add it, for builds; never the other way |
| CI runners | Anything on your private network | Never: they have no network client and their firewall denies private ranges |
| Your phone | Any machine | Only the phone page over HTTPS; no shell ([optional.md](optional.md)) |
| Another person | Your machines | No account on them. Team mode shares a bus space, not machines |

## Where the secrets live

| Secret | Lives | Never |
|---|---|---|
| SSH private keys | `~/.ssh/` on the machine that uses them, mode 0600, ideally passphrase-protected or in a hardware-backed agent | Copied to another machine |
| Agent sign-ins | The tool's own config under your home (macOS keychain for Claude Code) | In a repository or a shared folder |
| Cloud credentials for Terraform | Your password manager, read for one `terraform` run (`op run -- terraform apply`) | On an agent host |

## Rotate and revoke

| Event | Do |
|---|---|
| A machine is lost or retired | Remove its public key from `authorized_keys` everywhere; remove its bus key from `trust.json` on every machine; delete its SSH and signing keys on GitHub; revoke its GitHub token; remove it from the tailnet; sign it out of each agent account |
| Yearly, or when someone else had the machine | New SSH and signing keys; new tokens |
| A cloud host is done | `terraform destroy`; the host's tailnet entry and bus trust entry go with it |

## The risk, and why it is acceptable

**What an agent can do on a machine:** anything your user account can do there, with the credentials signed in on that machine: push branches to the repositories its token lists, spend the usage of the agent accounts signed in there, post to your bus.

**What it cannot do:** reach your laptop from another machine; use a credential that lives on a different machine; merge past branch protection; act in a cloud account (agent hosts carry no cloud credentials).

**What limits it:** foremAIn's guards refuse destructive git and edits to the shared main checkout; each track works in its own worktree; every refusal is in `audit.jsonl`. Per-machine keys and tokens mean one compromised machine is one revocation.

**What is left to you:** the physical security of the always-on machine; whether to keep agent sign-ins on a cloud host, where the provider's administrators could in principle reach the disk; who else holds administrator rights in the cloud account (the `aws-operator-only` module narrows this, and other administrators can still change policies).
