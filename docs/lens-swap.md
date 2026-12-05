# Replacing `lens` with `foremain-lens` on host-a

This is the phase 7 gate's last step (design section 17): host-a stops loading today's `lens` mod and loads
`foremain-lens` from this repository instead. Run each step in a terminal on host-a, then start a new Claude Code
session to see the result. It takes about five minutes and is undone with three commands.

`foremain-lens` starts in watch mode: a ✓/✗ row per tool call with its time, a live timer for long steps, a band
above the prompt, and the fun card rotation. It makes no model calls. Guide mode (narrated cards), `/lens files`,
`/needs`, work maps and the token and time cards are in today's `lens` only.

## Before

1. Install the release that carries phase 7, so `foremain fun` and `foremain.wasm` are beside each other:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh
   foremain fun stats
   ```

   `foremain fun stats` lists `mind`, `custom` and `card` with their sizes and the pack directories it read.

2. Private packs: every pack in `~/.config/fun/packs` whose `"kind"` names today's private deck must say
   `"kind": "custom"`. A pack of any other kind is not read. To add the full mind deck kept outside the repository:

   ```sh
   ln -s ~/.local/share/foremain/packs/minds.json ~/.config/fun/packs/minds.json
   ```

3. Bring the flashcard withheld list up to date, so the lens skips cards whose doc changed:

   ```sh
   foremain fun check
   ```

4. Note how today's `lens` is loaded, for the undo:

   ```sh
   claude plugin list
   ```

   Write down its id (`lens@<marketplace>`). If it is not listed, it is loaded with `--plugin-dir` or
   `CLAUDE_CODE_PLUGIN_DIRS`; note which.

## Swap

```sh
claude plugin disable lens@<marketplace>
claude plugin marketplace add dfarrel1/foremain
claude plugin install foremain-lens@foremain
```

For a `--plugin-dir` or `CLAUDE_CODE_PLUGIN_DIRS` load, remove today's lens directory from it instead of the
`disable` line.

A shell start-up line that runs `fun --at-most 30m` becomes `foremain fun --at-most 30m`.

## Check it worked

In a new Claude Code session on host-a:

| Do | See |
|---|---|
| `claude plugin list` (in a terminal) | `foremain-lens@foremain` enabled; `lens@<marketplace>` disabled |
| `/lens` | `lens is in watch mode. /lens watch \| off` |
| Ask for any shell command, such as `ls` | A `✓ <clock time> ls <duration>` row after the call, and the `◉ lens watch` band above the prompt |
| `/fun mind` | A quotation in a dotted `┈ ┊` frame, captioned `✦ for fun` |
| `/nofun`, then `foremain fun --at-most 0` in a terminal | No card from either: they share `~/.config/fun/off` |
| `/fun` | Cards back on |

If a row or card is missing, `claude --debug` logs one line per hook the engine skipped, naming `foremain-lens` and
the reason.

## Undo

```sh
claude plugin uninstall foremain-lens@foremain
claude plugin enable lens@<marketplace>
```

For a `--plugin-dir` load, put today's lens directory back. Start a new session. Today's `lens` keeps its own
stored mode and cards; `foremain fun` and the packs are unaffected by the undo.
