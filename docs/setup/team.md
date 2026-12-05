# Working with other people

When a second person joins, two things change. Your agents now read text other people wrote (their posts, their asks, their branches), so what those agents can reach on your machine matters more. And the team needs one answer to "who is a member", which should come from your organization, not from each person's say-so. This page covers both: a separate work environment per person, so an agent never runs where your personal shell history, cloud credentials or SSH keys live, and the organization that holds everyone's identity on the forge and in each agent tool. Design 39.8 and 39.9 are the reference.

## What you can skip

| Stage | Setup | Skip it until |
|---|---|---|
| 1 | Your own user account, as on day one ([README.md](README.md)) | You work alone |
| 2 | A dedicated OS user for agent work on each person's computer | A second person joins, or you want agents away from personal files |
| 3 | A Linux VM or dev container per person, holding only the work repositories | You want the same image for every teammate, or a boundary stronger than a second user |
| 4 | The team's organization on GitHub or Forgejo, with single sign-on, and an organization plan for each agent tool | The team works on anything you would not post publicly |

## A dedicated OS user

One standard (non-administrator) user per person, used only for agent work. foremAIn, the agent tools and their sign-ins are installed for that user, and the work repositories are cloned under its home. Your everyday user keeps your personal files, and the work user cannot read them.

| Step | macOS | Linux | Check |
|---|---|---|---|
| 1. Make the user | `sudo sysadminctl -addUser agentwork -fullName "Agent work" -password -` (it asks for the password; no `-admin`) | `sudo useradd -m -s /bin/bash agentwork` | `id agentwork` shows no `admin`, `sudo` or `wheel` group |
| 2. Close your own home to it | `chmod 700 ~` as your everyday user | `chmod 700 ~` as your everyday user | As `agentwork`: `ls ~<you>` says Permission denied |
| 3. Let its services run | A launchd agent runs only while its user is logged in: log the work user in once after each boot (fast user switching keeps both sessions) | `sudo loginctl enable-linger agentwork`, so its user units run while it is logged out | macOS: `launchctl print gui/$(id -u agentwork)` as that user; Linux: `loginctl show-user agentwork` shows `Linger=yes` |
| 4. Work as it | `sudo -iu agentwork`, or a terminal profile that starts with it | `sudo -iu agentwork`, or `ssh agentwork@localhost` with its own key | `whoami` prints `agentwork` |
| 5. Install foremAIn and the agent tools, and sign in to each tool as this user ([agent-accounts.md](agent-accounts.md)) | | | Each tool's status command shows the organization plan (below) |
| 6. Give it its own GitHub or Forgejo token and its own commit-signing key ([github.md](github.md)); publish the signing key on the forge as a signing key | | | `gh auth status`; `git config user.signingkey` |
| 7. Require isolation: add `security:` / `  isolation: required` to `~/.config/foremain/config.yaml` | | | `foremain doctor` shows `home.isolation ok`, and exits 1 if a personal file ever appears in this home |

With `isolation: required`, `foremain serve`, the service installs with `--apply` and `foremain team join` refuse on a home that holds a non-empty shell history, cloud credentials, a kubeconfig, a registry login, `.netrc`, a package-registry token file or an SSH private key, naming each by class and path (never by content). An SSH key the work user made for its own forge access is one of those; keep it in an SSH agent or a hardware key, or accept the warning with the default setting instead of `required`.

foremAIn's own state is private to the user who runs it (files 0600, directories 0700); `cargo xtask isolation-e2e` proves that a second OS user on the same machine can read none of it (design 39.5, C5).

## A VM or dev container

A Linux VM gives a boundary that does not depend on file modes, and one image every teammate can start from.

| Step | Do | Check |
|---|---|---|
| 1 | Start a Linux VM (Lima, UTM, a cloud agent host from [machines.md](machines.md)) or a dev container with its own home volume | `uname -a` inside it |
| 2 | Share only the work repositories into it, or clone them inside; never mount your home directory | `ls /` and `mount` show no host home |
| 3 | Inside, make the work user as above (steps 1 to 7) | `foremain doctor` shows `home.isolation ok` |
| 4 | Sign in to the agent tools inside the VM, not by copying a sign-in from the host | Each tool's status command, inside |
| 5 | Join the VM to the team's private network as its own machine, with its own bus key ([network-and-bus.md](network-and-bus.md)) | `foremain bus status` lists it |

## The team's organization on the forge

The team directory names one organization on one forge, and only its active members can join. Membership comes from the organization's identity provider, so when someone's organization account ends, their access ends too.

| Step | GitHub | Forgejo or Gitea | Check |
|---|---|---|---|
| 1. The organization | An organization with SAML or OIDC single sign-on enforced (GitHub Enterprise Cloud) | An organization on a forge whose sign-in is your identity provider (OIDC) | A member's profile shows the organization |
| 2. The admin's token | `gh auth refresh -s read:org`, then authorize the token for the organization's single sign-on | A token from a member of the organization in `FOREMAIN_FORGE_TOKEN` | `foremain team check-members --state <checkout>` reports the admin as `member` |
| 3. Create the team | `foremain team create <name> --state <checkout> --organization github:<org> --forge-login github=<you>` | `foremain team create <name> --state <checkout> --organization forgejo:<org> --organization-url <https address> --forge-login forgejo=<you>` | `team/directory.json` names the organization |
| 4. Each person joins | `foremain team join <invite> --forge-login github=<login>` | `foremain team join <invite> --forge-login forgejo=<login>` | The join request carries the login |
| 5. An admin admits | `foremain team admit <request> --state <checkout>`; it refuses anyone who is not an active member | Same | A refused admit changes nothing |
| 6. Watch for departures | `team:` / `  membership_check: on` in an admin's user config, with the keeper installed: once a day the keeper checks every person and raises one ask to that admin for each person who left the organization | Same | `foremain asks list` |
| 7. Remove a person who left | `foremain team remove <handle> --state <checkout>`, then push; every member's daemon refuses them without a restart | Same | `foremain team status --removed <party>` lists what they still held |

The team's state repository is itself a repository in that organization, with branch protection on its default branch, so a change to the directory takes a signed commit by an admin and a review.

## An organization plan for each agent tool

foremAIn never holds an agent tool's sign-in. Each person signs in to each tool with an account their organization manages, so the organization can see the seat, set its data policy and remove it when the person leaves.

| Tool | Organization plan | Sign in as the work user |
|---|---|---|
| Claude Code | Claude Team or Enterprise, with single sign-on where the plan offers it | `claude`, then `/login` with the organization account |
| Codex CLI | ChatGPT Business or Enterprise | `codex login` with the workspace account |
| Gemini CLI, Antigravity | Gemini Code Assist Standard or Enterprise, on Google Workspace or Cloud Identity accounts | Sign in with the organization's Google account when the tool asks |
| pi, Hermes | A local model needs no account; a hosted provider's organization or team account otherwise | The tool's own config, under the work user |

In each plan's admin console, check the data-use setting (whether prompts may be used for training) and who holds the administrator role; agents never use an administrator account.

## Least privilege

| Grant | Why |
|---|---|
| A standard user, never an administrator, for agent work | An agent can do what its user can; an administrator can read every home |
| Tokens and signing keys made for the work user, not shared with your everyday user | Revoke one environment without the other |
| Organization accounts for every tool and the forge | Leaving the organization ends access everywhere at once |
| `isolation: required` on the work user | A personal file that lands in the work home stops the services until it is moved |

## Rotate and revoke

| Event | Do |
|---|---|
| A person leaves | Remove them from the organization; the keeper's next daily check asks an admin to run `foremain team remove`; revoke their forge tokens; remove their seats in each tool's admin console |
| A work user or VM is retired | Remove its bus key from `trust.json` on each of your other machines ([machines.md](machines.md#rotate-and-revoke)); delete its forge token and signing key; sign it out of each tool; delete the user (`sudo sysadminctl -deleteUser agentwork` or `sudo userdel -r agentwork`) or the VM |
| A personal file shows up in the work home | `foremain doctor` names it; move it out, or delete it from that user |

## The risk, and why it is acceptable

**What an agent can do:** anything the work user can do: read the work repositories and the work user's own sign-ins, push with its token, post to the team space.

**What it cannot do:** read your personal shell history, cloud credentials or SSH keys, which live in another user's home or outside the VM; act as another teammate, whose posts are signed by their own keys; stay in the team after its person leaves the organization and is removed.

**What limits it:** file modes and separate users (or the VM boundary); `home.isolation` refusing to start services next to personal files; the organization's membership checked at admit and daily; mutual TLS and signed events on the team link.

**What is left to you:** keeping administrator rights off the work user; leaving the organization's single sign-on on; removing a departed person promptly when the keeper asks.
