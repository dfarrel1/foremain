# The password manager

A password manager with a command-line tool is where every credential lives: GitHub tokens, cloud keys, the bus authority's key. foremAIn holds no credentials and has no store of its own; it expects yours. Start with the password manager you already use, its CLI on your laptop, and one vault that holds only what agents may use. A secret is read at the moment a command needs it, handed to that one command, and never printed or written to a file. That is what makes the risk small: the value never lands in a file, so it cannot leak into a transcript, a commit or the bus.

Examples below use the 1Password CLI (`op`). Bitwarden (`bw`, or Bitwarden Secrets Manager's `bws`), `pass`, OpenBao or Vault, and the OS keychain fit the same pattern.

## What you can skip

| Piece | Skip it until |
|---|---|
| The CLI and an agent vault on your laptop | Never: the GitHub token comes from it on day one |
| A reference file per repository (`refs.env`) | A command needs more than one secret |
| A service account on the always-on machine | A machine must restart work unattended, for example after a reboot while you are away |

## The rules

| Rule | How |
|---|---|
| Read at the moment of use | `op run --env-file refs.env -- <command>`: the command gets the values in its environment and they vanish when it exits |
| One batched read per step | Wrap the whole step in one `op run`, not one `op read` per value. Each read can raise a fingerprint prompt; a stream of prompts trains you to approve without reading |
| Never print | No `echo $TOKEN`, `env`, `printenv`, `set -x` or `cat` of a file holding a value. A printed value is in the agent's transcript on disk |
| Never write a value to a file | No `.env` holding values. A file of references is safe to commit |
| Pipe a new secret straight to its store | `op read ... \| gh auth login --with-token`; `... \| gcloud secrets versions add <secret> --data-file=-` |
| Agents get a separate vault | Only the vault named `Agents` (or similar) is ever referenced from agent commands; your personal vault never is |

A reference file holds names and references, never values:

```sh
# refs.env: safe to commit
GH_TOKEN=op://Agents/github-acme/token
CLOUDFLARE_API_TOKEN=op://Agents/cloudflare-dns/credential
```

```sh
op run --env-file refs.env -- ./deploy.sh
```

`op run` also masks those values in the command's output.

## A service account for unattended restore

An always-on machine that reboots while you are away cannot ask for your fingerprint. A 1Password service account (or a Bitwarden Secrets Manager machine account) can read secrets without you.

| Setting | Value | Why |
|---|---|---|
| Vaults | One, holding only what the machine needs to restart its work | Nothing else is readable |
| Permission | Read only | It cannot change or delete items |
| Expiry | The shortest your restore pattern allows; renew it on a schedule | A copied token stops working |
| Where the token lives | Best: the machine's OS keyring (the Linux kernel keyring through `keyctl`, or the Secret Service), loaded into `OP_SERVICE_ACCOUNT_TOKEN` only for the step that needs it. foremAIn's session restore reads `~/.config/foremain/op-service-account.token` instead, and only when the file is mode 600 ([services.md](services.md#sessions-that-survive-a-restart)): a token at rest, which the narrow vault, read-only permission and expiry make acceptable | Never in a shell startup file, a repository or a launcher script |

Create it with `op service-account create <name> --vault <vault>:read_items --expires-in <duration>` and pipe its output straight to where it will live on the target machine (over `ssh` standard input, never through your screen); the token is shown once.

## foremAIn's part

| Part | Status |
|---|---|
| foremAIn config holds no credential values; examples use references | Built |
| A redaction filter for common token shapes on session text that foremAIn shows (lens) | Built |
| The `secrets` extension point: config holds a reference and a provider command (`op read {ref}`), foremAIn resolves it for one child process and drops it; fails closed | Designed (design 14.3). Until it is built, wrap commands with `op run` yourself |
| `redact` across every hook output, bus summary and push payload | Designed |

## Rotate and revoke

| Event | Do |
|---|---|
| A value was printed in a session | Rotate that credential: it is in the transcript on disk |
| A service-account token may have leaked | Delete the service account in the password manager's admin console; make a new one |
| You stop using a machine | Delete its service account; remove its sign-in to the password manager |
| On a schedule | Rotate the tokens in the agent vault when they expire; delete the old ones after the new ones work |

## The risk, and why it is acceptable

**What an agent can do:** run a command that receives a secret's value in its environment; a confused or hostile command could print it or send it somewhere.

**What it cannot do:** read your personal vault; read anything without a prompt you approve (on your laptop) or outside the service account's one vault (on the always-on machine); find a credential in a file, apart from the restore token if you chose to keep one, and that token reads one vault only.

**What limits it:** the agent vault holds only narrow, expiring credentials; each step reads once; `op run` masks values in output; foremAIn stores none.

**What is left to you:** what goes in the agent vault, and reading each fingerprint prompt. An unexpected prompt is a question about what is running, not a formality.
