# site

The landing page, published to GitHub Pages by `.github/workflows/pages.yml` once the
repository is public. Static pages: no framework, no external requests, fonts served from the site,
light and dark through `prefers-color-scheme`. Every page is built on one design system,
`design/system.css`; its rules are `design/README.md` and its reference page is `design/index.html`.

## Files

| File | What it is |
|---|---|
| `index.html` | the home page, with the two terminal captures and the showcase written into it |
| `*/index.html` | the other pages: `inchworm/` and `inchworm/why/`, `audit/`, `history/` (its 3D map, `history.js`, draws with three.js r160, MIT, vendored in `history/vendor/three/`; a grid of the same components by area and month sits below it and stands in on reduced motion; each component has a drill-down), `bus/` (with a copy of the `bus watch` capture), `observability/`, `fun/`, `unschmuckify/`, `lite/`, `skills/` and one page per skill, `setup/`, `wip/` |
| `start/` | the page for designers, sent as a link of its own: no site header, and no other page lists it. Its first screen replays one recorded run on the board of the exercise (`board.js`, `board.css`). `starter/` is the bakery folder a reader opens in Claude on a Mac or on Linux; `starter-windows/` holds the files that differ on Windows; `bakery-mac-linux.zip` and `bakery-windows.zip` are the two downloads, packed again whenever a folder changes. `tools/start/` holds the page's sources, the recorded run and the checks (`checkkit.py` for either folder, `check-windows.ps1` for the Windows download) |
| `assets/nav.css` | the shared header, footer and home showcase |
| `design/system.css` | the design system: every colour, font, size and shared component; linked first by every page |
| `design/README.md`, `design/index.html` | its rules (tokens, components, pictures, brand) and its reference page |
| `unschmuckify/` | the unschmuckify page: foremAIn-lite's live checker (`app.js`, `data.js`, the two `.wasm.gz` checkers and the fixture pages in `vendor/previews/`) and the generated parts of `index.html`, all written by `unschmuckify-dev site build --foremain <this checkout>` in dfarrel1/foremain-lite; `unschmuckify.css` draws them in the design system's tokens; `scenes/redpen.webp` is the one drawn scene, made with flowgen in the audit page's style: the foreman crossing out flagged phrases on a printed reply |
| `assets/anatomy.css` | the bus and observability pages' own layout for their anatomy figures, on the design system's tokens: the wide and tall drawing of each lead figure, the numbered steps under it, the SVG roles |
| `assets/brand/` | the inchworm mascot from `docs/readme/`: the wordmark (light and dark WebP) that leads the home page, and `mascot-dark.svg` beside the inchworm page's title and in every footer; `assets/icon.svg` is its head in every header |
| `assets/hero/` | the home page hero illustration, light and dark WebP (1800 x 800), made with flowgen; the README shows the same picture from `docs/readme/hero-*.webp` |
| `assets/tiles/` | the showcase pictures: a screenshot of a real figure, capture or frame from each page, 600 x 375 JPEG |
| `assets/site.css` | the home page's own layout, on the design system's tokens |
| `assets/site.js` | the copy buttons |
| `assets/icon.svg` | the page icon |
| `fun/deck.js` | every card face `foremain fun deal` prints, written by `site/tools fun` (`tools/src/fun.rs`), which deals every card with the real binary under `script`, checks each face redraws byte for byte, and writes the fun page's first card, wall and two tmux captures between its `fun:<name>` markers; `fun/fun.js` draws from it |
| `tools/` | a standalone Rust crate (standard library only, its own workspace): the captures, the numbers and the checks |

## Commands

```sh
cargo run --manifest-path site/tools/Cargo.toml -- check             # numbers, captures, placeholders, then Chrome
cargo run --manifest-path site/tools/Cargo.toml -- measure --write   # put the measured numbers on the page
cargo run --manifest-path site/tools/Cargo.toml -- capture           # rebuild foremain and rerun both captures (needs tmux)
cargo run --manifest-path site/tools/Cargo.toml -- fun --bin target/debug/foremain  # the fun page's deck, wall and captures (needs script and tmux)
python3 -m http.server 8000 --directory site                          # preview at http://127.0.0.1:8000/
```

`check` loads the landing page and the audit page in headless Chrome (`$CHROME`, else Chrome
on `PATH` or the macOS application) in the light and the dark scheme, at 1440, 1280 and 390 px,
and fails when a page scrolls sideways, an element's right edge passes the page (inside a box
that scrolls on its own excepted), a command box is cut off, an output box is cut off at 1440 px, a `<pre>`
carries no `data-box` mark, or any visible text has less than 4.5:1 contrast (3:1 for large
text). It also fails when either run is not in the scheme it asked for.

## Where each number comes from

Every number is in an element with `data-measure="<key>"`; `check` measures the key from the
tree and fails if the page says anything else. The fix is `measure --write`.

| Key | On the page | Measured as |
|---|---|---|
| `adapters` | harness adapters | the harnesses `foremain adapter install` accepts: the length of `Harness::ALL` in `crates/foremain-core/src/harness.rs` plus the entries of `OTHER_ADAPTERS` in `crates/foremain/src/adapter_cmd.rs` |
| `guard-cases` | guard cases through every hook | the sum of the case minimums in `t.finish(<suite>, <n>)` in `crates/foremain/tests/parity_guards.rs`; each suite replays through every harness's hook input and fails when fewer cases run |
| `tests` | tests | the `#[test]` functions under `crates/`, rounded down to a multiple of 50 and written `<n>+`, so an added test does not move the page |
| `skills` | skills | the directories under `skills/` that hold a `SKILL.md` |

## The captures

`capture` builds `foremain` from this tree, writes a fixture home directory in a temporary
folder, runs `foremain top` (96 x 23) and `foremain bus watch` (132 x 16) in a detached tmux
pane, copies each pane with its colours (`tmux capture-pane -e`), and writes them into
`index.html` between the `capture:top` and `capture:watch` markers as HTML spans, and the
watch capture again into `bus/index.html` (`check` fails if the two copies differ). The
fixture (`tools/src/capture.rs`):

- three computers, `host-a` (the one running `top`), `host-b` and `host-c`;
- on `host-a`, a Codex CLI session in foremAIn's session registry, with its rollout file;
- `host-b` and `host-c` as the `top --json` documents those computers print, read through an
  `ssh` stand-in on `PATH` that runs the configured command locally;
- one bus, `team`, in the bus wire format: requests, an acknowledgement, a decision and status lines.

Times are written relative to the moment of the capture. Repositories are `acme/widgets`
and `acme/gadgets` under `example.com`. The same run writes the start of
`adapters/claude-code/plugin/hooks/hooks.json` faint behind the first screen.

## The nav

Every page carries the same header and footer, written into it by `site/tools` from one
list, `site/tools/src/nav.rs`, which puts each page in one of four groups (the tool, the
doctrine, the take-out modules, the story) with a one-line hook. The header is the
wordmark, the current page's name and one menu per group; on a phone one button opens the
same groups full screen. The footer links the next page in the group and every page.
The home page's showcase, one tile per page in the same groups with a picture from that
page, is written from the same list; `check` also fails when it is out of date or a tile's
picture in `assets/tiles/` is missing.

A quote marked `<blockquote data-src="<repository path>">` must stay word for word: `check`
fails when a paragraph or table cell in it is no longer in that file (the inchworm page quotes
`skills/inchworm/SKILL.md` this way). Copy the current text in when the file changes. Styles are `assets/nav.css`; no script.

```sh
cargo run --manifest-path site/tools/Cargo.toml -- nav --write   # write the header and footer into every page
```

`check` fails when an HTML page under `site/` (outside `tools/` and `vendor/`) is not in
the list, a listed page does not exist, a page's header or footer differs from what
`nav --write` writes, or one of their links does not resolve. A new page: add it to the
list, put `<!-- nav:start --><!-- nav:end -->` after `<body>` and
`<!-- foot:start --><!-- foot:end -->` before `</body>`, and run `nav --write`.
