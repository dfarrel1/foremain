# GitHub

GitHub is where an agent's work lands: a branch, a pull request, a CI run. To push a branch and open a pull request, an agent needs a token. Start with one fine-grained token for one owner, listing only the repositories you work in, with Contents and Pull requests write, expiring in 30 days, handed to the `gh` CLI from your password manager. The risk is small because of what the token cannot do: it reaches no other repository, changes no settings, and expires. Branch protection on main means nothing an agent pushes reaches main until the checks pass and you merge.

## What you can skip

| Piece | Skip it until |
|---|---|
| One fine-grained token, one owner | Never: day one |
| A token per owner, and identities chosen by folder | You work in repositories of more than one owner (your account and an organization) |
| Branch protection and signed commits | Before agents open pull requests you will merge |
| Merge queue | Several agents open pull requests to one repository at once |
| A GitHub App and self-hosted runners | GitHub-hosted runners are too slow or too small, and the repository is private |

## A fine-grained token

In GitHub: Settings, Developer settings, Personal access tokens, Fine-grained tokens, Generate new token.

| Field | Set | Why |
|---|---|---|
| Resource owner | Your account, or the organization | A fine-grained token has exactly one owner |
| Expiration | 30 days | A leaked token stops working on its own |
| Repository access | Only select repositories: the ones you work in | Every other repository is out of reach |
| Contents | Read and write | Push branches |
| Pull requests | Read and write | Open, update and comment on pull requests |
| Metadata | Read (added automatically) | Required |
| Commit statuses, Checks, Actions | Read | Watch CI on a pull request |
| Issues | Read and write, only if you use `foremain issue take` | Assign and comment on issues |
| Workflows | Not granted | Writing `.github/workflows/` would let a branch change what CI runs and which secrets it reaches |
| Administration, Secrets, Environments | Never | Settings and secrets stay with you |

An organization can require an owner's approval for fine-grained tokens; the token works once approved.

Give it to `gh` without the value appearing on screen or on disk outside `gh`'s own store:

```sh
op read 'op://Agents/github-acme/token' | gh auth login --with-token
gh auth status
```

`op` is the 1Password CLI; any password manager CLI that prints one value to a pipe works the same way ([secrets.md](secrets.md)). For `git push` over HTTPS, `gh auth setup-git` makes git use the same token.

### Why not a classic token

A classic token with the `repo` scope reaches every repository your account can reach, in every organization you belong to, with your full rights in each, including administration where you are an administrator. It can be created with no expiry. A fine-grained token is limited to one owner, listed repositories and named permissions.

### Several owners and identities on one machine

This follows [MULTI-GIT-USERS.md](https://github.com/dfarrel1/dots/blob/main/MULTI-GIT-USERS.md) in the dots repository, the pattern the maintainer uses: the folder a repository is cloned into decides which identity works on it, so nothing depends on remembering which account is active.

| Piece | How | Decides |
|---|---|---|
| Folder layout | `~/src/github.com/<owner>/<repo>` for every clone | Everything below keys on the `<owner>` part of the path |
| Git author and signing key | `[includeIf "gitdir:~/src/github.com/<owner>/"]` in `~/.gitconfig`, pointing at one small file per identity with `user.name`, `user.email`, `user.signingkey` | Who a commit says it is from, and which key signs it |
| SSH key for push | One `Host gh-<identity>` alias per identity in `~/.ssh/config` with its own `IdentityFile` and `IdentitiesOnly yes`, and a git `insteadOf` rule that rewrites `https://github.com/<owner>/` to `ssh://git@gh-<identity>/<owner>/` | Which key pushes |
| `gh` | `gh` ignores all of the above: it keeps one active account. Before any `gh` command in a repository of another owner, `gh auth status`, then `gh auth switch -u <account>` | Who a pull request, comment or issue is posted as |

A fine-grained token has exactly one resource owner, so an identity that works in two owners' repositories needs two tokens, and `gh` cannot hold two tokens for one login. Give each owner its own `gh` config directory, set by the folder rather than by a wrapper around `gh`: with direnv, an `.envrc` in `~/src/github.com/<owner>/` holding `export GH_CONFIG_DIR=~/.config/gh-<owner>`. Sign each directory in once: `op read 'op://Agents/github-<owner>/token' | GH_CONFIG_DIR=~/.config/gh-<owner> gh auth login --with-token`.

Use a separate token per machine as well. Then a lost machine is one revoked token.

## Branch protection, signed commits and the merge queue

On each repository, add a ruleset for the default branch (Settings, Rules, Rulesets):

| Rule | Effect |
|---|---|
| Require a pull request before merging | Nothing reaches main by a direct push |
| Require status checks to pass | A red check blocks the merge |
| Require signed commits | Every commit carries a key GitHub knows |
| Block force pushes; restrict deletions | Main's history cannot be rewritten or removed |
| Empty bypass list | Your own token, which acts with your rights, cannot skip the rules either |
| Require merge queue (optional) | Each pull request is tested on top of the ones ahead of it before it merges, so parallel agents do not break main between them |

foremAIn never merges a pull request on its own. A person merges, or a merge job the person set up merges only what the ruleset already allows.

Signed commits with an SSH key, one per machine:

```sh
ssh-keygen -t ed25519 -f ~/.ssh/signing_ed25519 -C "signing key, host-a"
git config --global gpg.format ssh
git config --global user.signingkey ~/.ssh/signing_ed25519.pub
git config --global commit.gpgsign true
```

Add the `.pub` on GitHub as a Signing key (Settings, SSH and GPG keys). A key held in a hardware-backed agent asks for a touch or fingerprint for every commit; agents then make one signed commit per pull request update rather than many small ones.

## Self-hosted runners and the GitHub App

**A public repository must never use self-hosted runners.** Anyone can open a pull request from a fork, and the workflow runs their code on your runner. GitHub's own documentation says the same. Use GitHub-hosted runners for public repositories.

For private repositories, the `gce-runner-pool` module in [foremain-infra](https://github.com/dfarrel1/foremain-infra) creates one Spot VM per queued job and deletes it when the job ends. It authenticates as a GitHub App, not as you:

| Step | Do |
|---|---|
| 1 | Create a GitHub App (Settings, Developer settings, GitHub Apps) with Repository permissions: Administration read and write (to register a just-in-time runner), Actions read, Metadata read. Webhook off |
| 2 | Install it on the pool's repositories only |
| 3 | Generate its private key and pipe the registration JSON straight into the cloud secret: `{app_id, private_key, scope, owner, repos, label, runner_group_id, max_vms}` into `gcloud secrets versions add <secret> --data-file=-`. Delete the downloaded `.pem` |
| 4 | `terraform apply` the module; set `runs-on` to the pool's label in the private repositories' workflows |

Why an App: it acts under its own identity, its installation lists the repositories it reaches, the tokens it mints last an hour, and uninstalling it revokes everything at once. Each runner gets a single-use registration, a logs-only cloud identity, and no route to private address ranges.

## Where the secrets live

| Secret | Lives | Never |
|---|---|---|
| Fine-grained tokens | The password manager, and `gh`'s store on the machine that uses it (keyring, or `hosts.yml` mode 0600) | In a repository, an `.env` file, a transcript or the bus |
| Signing and SSH keys | `~/.ssh/` on their own machine | Copied between machines |
| GitHub App private key | The cloud secret store, piped in | On disk after step 3, or on a runner |

## Rotate and revoke

| Event | Do |
|---|---|
| Token expires (GitHub emails you before it does) | Make a new token with the same settings, store it, `gh auth login --with-token`, delete the old one |
| Token may have leaked | Delete it at once in Settings, Fine-grained tokens; GitHub also revokes tokens it finds in public commits |
| Machine lost | Delete that machine's token, SSH key and signing key on GitHub |
| App key may have leaked | Generate a new key in the App's settings, update the secret, delete the old key; or uninstall the App |

## The risk, and why it is acceptable

**What an agent can do with the token:** push branches and open, update and comment on pull requests in the listed repositories; read their CI status.

**What it cannot do:** push to or rewrite main past the ruleset; merge without passing checks; change settings, secrets or workflows; touch any unlisted repository; act after the token expires.

**What limits it:** the token's scope and expiry; the ruleset with an empty bypass list; foremAIn's guards refuse force-push without lease and `git branch -D` locally; every branch comes from a track with a named owner; GitHub's security log records every use of the token.

**What is left to you:** reading pull requests before you merge; which repositories the token lists; whether to grant Issues write.
