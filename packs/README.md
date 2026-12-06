# Card packs

A pack is a JSON file of cards that `foremain fun` draws from. Each file follows the `pack.v1` format, described by [schemas/pack.v1.json](../schemas/pack.v1.json): a `kind` naming the deck its cards join (`mind`, `custom` or `card`), an `items` array of cards, and `schema_version: 1`. A pack of any other kind is not read.

| File | Kind | What it holds |
|---|---|---|
| [minds.json](minds.json) | `mind` | Quotations, each with its author, source and the concept it illustrates; built into the binary |
| [sample-minds.json](sample-minds.json) | `mind` | Public-domain quotations; built into the binary |
| [examples/agent-life.json](examples/agent-life.json) | `custom` | Custom cards with art, an example of a pack a person installs |

`foremain fun` reads the built-in packs and every pack in `${XDG_CONFIG_HOME}/fun/packs/` (usually `~/.config/fun/packs/`); copy a pack there to add its cards. `foremain fun check` checks every card's art and exits 1 when any fails, and `foremain fun stats` prints the size of each deck. The card fields each kind takes are listed in the schema's `items` description.
