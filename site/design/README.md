# The foremAIn site design system

One stylesheet, `site/design/system.css`, holds every colour, font, size and shared component of the
site. Every page links it first in `<head>`. A page may add a stylesheet for what is unique to it
(the home hero, the audit scenes, the history map), written with these tokens only. The reference
page, with each component drawn in light and dark, is [/design/](https://dfarrel1.github.io/foremain/design/)
(`site/design/index.html`). `cargo run --manifest-path site/tools/Cargo.toml -- check` enforces the
rules marked **checked**.

## Tokens

| Token | Light | Dark | Use |
|---|---|---|---|
| `--paper` | `#f4f4ef` | `#0c1117` | page background |
| `--panel` | `#ffffff` | `#111821` | boxes: tables, cards, captures |
| `--grid` | `#e5e7e0` | `#141c25` | the drafting grid behind a hero |
| `--rule` | `#d3d6cf` | `#27323e` | borders and dividers |
| `--line` | `#7f8892` | `#6f7c89` | strokes in a technical figure |
| `--ink` | `#15202b` | `#e6edf3` | text |
| `--quiet` | `#4a5562` | `#9eabb8` | secondary text, captions, table heads |
| `--accent` | `#17663a` | `#6fd08f` | the one accent: done, built, the "AI" in the name |
| `--accent-soft` | `#dcebdf` | `#15301f` | a fill behind the accent |
| `--link` / `--link-soft` | `#1d5594` / `#e3edf8` | `#86bdf2` / `#162537` | links; a second series in a figure |
| `--warn` / `--warn-soft` | `#805400` / `#fbefd6` | `#e6c35c` / `#33291a` | a warning |
| `--fail` / `--fail-soft` | `#b02a1e` / `#fbe9e6` | `#ff8b80` / `#3a1d1c` | a failure or a refused action |
| `--code-bg`, `--term-*`, `--t0`..`--t15` | | | code blocks and real terminal captures only |

Colour carries meaning, never decoration: green is the work that is done or the thing to look at,
blue is a link or a second series, amber and red are a warning and a failure. No gradients, no
purple, no rainbow series. **Checked:** a colour literal (`#hex`, `rgb()`, `hsl()`) in any page or
stylesheet outside `system.css` fails, except inside an SVG drawing file and the vendored three.js.

Type: IBM Plex Sans for text, IBM Plex Mono for commands, paths, labels and captures, Source Serif 4
for `h1` and `h2` (the same families as foremAIn-lite, self-hosted under `fonts/`, SIL OFL).
Sizes 13, 15, 17, 20, 28, 44 px (`--fs-1`..`--fs-6`); nothing smaller than 13 px except inside a
terminal capture. **Checked:** a `font-family` outside `system.css` that names a font instead of
`var(--sans)`, `var(--mono)` or `var(--serif)` fails.

Spacing: 4, 8, 12, 16, 24, 32, 48, 72 px (`--s-1`..`--s-8`). Reading column `--page` (1120 px),
figures and the header up to `--page-wide` (1400 px), running text at most `--measure` (44em).

## Components

| Component | Markup | Rule |
|---|---|---|
| Header, footer | written by `nav --write` from `site/tools/src/nav.rs`; the header is the sitenav (`site/assets/sitenav.css`, `sitenav.js`), the group menus and footer `site/assets/nav.css` | never edited by hand. Header: the compact lockup; this page's sections (`SECTIONS` in `nav.rs`, at most six short labels, the one in view underlined in the accent); a hairline; the four group menus; GitHub as its mark and the word. Labels never break; sticky with a translucent ground; below 1320 px the sections take a second row that scrolls sideways; below 900 px the menus fold into one Menu button. **Checked:** every section id is on its page |
| Hero | `<header class="intro">` with `.kicker`, `h1`, `.dek`, `ul.chips` | the h1 states what the page shows; the dek is one or two sentences; the first screen holds a real picture of the thing (`.intro-grid`) |
| Section | `<section class="block"><div class="wrap">` | the `h2` states the claim the section proves, not a topic ("Checking one PR takes 3,570 tokens", not "Performance") |
| Figure | `<figure class="fig">` + `<figcaption>` | every figure has a caption that says what to look at |
| Card | `.cards > .card` | for a set of parallel things with a picture or a link each; never one card per sentence |
| Code | `<pre class="code">`, `.p` for the prompt, `.c` for a comment | |
| Terminal | `.stage` > `.stage-head`, `.term > pre.term-lines`, `.stage-foot` | real output of the real binary, captured by `site/tools capture` |
| Command copy | `.cmd > pre + button.copy` | one command a reader will paste |
| Table | `<table>`, `class="stack"` to stack rows on a phone, each `<td data-l="<column head>">` so a stacked cell keeps its column name | for comparisons; a list of three things is a sentence |
| Callout | `.callout`, `.callout.warn`, `.callout.fail` | at most one per section |
| Numbers | `.numbers` | measured numbers only, each with where it is measured |
| Steps | `ol.flow` | three to six steps, all in one row of equal columns with the arrows between them; below 1024 px one column with down arrows. It never wraps partway. **Checked:** a flow whose steps sit on more than one row, or that has more than six steps, fails |
| Before and after | `.two > .before + .after`, each with `.lab` | |
| Next in group | written by `nav --write` into the footer | |
| Where it lives | `<aside class="lives">` with an `h3` and a `dl`: files, commands, tests | one per component; every entry links to the file, at the line where it matters, on GitHub main |
| Drill-down | `<details class="drill"><summary>` one line `</summary>` link `</details>` | a one-line summary and the link; never the full text |

## The real material is one click away

A page explains and illustrates; the source stays in the repository. A link to a line of a
Markdown file carries `?plain=1` (`SKILL.md?plain=1#L19-L21`): GitHub ignores the line on a rendered
`.md` and opens its top. **Checked.** Never paste a source file,
a skill's text or long code into a page. Each claim and each part of a figure links to the exact
file, at the exact line where it matters, on GitHub main. A quote is at most one sentence, and only
where the exact wording is the point. A command a reader will run is shown whole (`.cmd`).

## Light and dark

Every picture reads in both schemes. **Checked:** an `<img>` of a capture, a table or a figure
sits in a `<picture>` with a `<source media="(prefers-color-scheme: dark)">`, or is an SVG drawn
with `currentColor` or these tokens; a picture that reads on both (a photo, a drawn scene) carries
`data-theme="neutral"`; so does a render of a printed page or a slide (white paper reads on both).
A terminal capture is drawn in the terminal tokens, so it follows the scheme.
A screenshot of a page is taken twice, once in each scheme. The home showcase tiles are the top of
each page's first screen, at a size where the headline is readable, in light and in dark.

## Illustration

Three kinds of picture, chosen by what the reader needs:

| Kind | When | House style |
|---|---|---|
| Drawn scene | the cost or the feel of a problem, a moment a person recognises (the audit page's scenes) | the audit scenes' style: a hand-inked, colour-washed illustration of one worker in one situation, `site/audit/scenes/<character>/<name>-scene.webp` and its `-fix` pair; the characters are the A2 family in `site/audit/characters/`. Made with a specialist image model, never drawn in code |
| Technical figure | how it works: files, processes, machines, messages, Zenoh keys, the order of events | fixed hand layout (the `visualization` skill), SVG with the tokens, every arrow labelled, real names of files and commands, no auto-layout |
| Real capture | what it looks like | the terminal capture or a screenshot of the real thing, in both schemes |

A page about a mechanism leads with a technical figure or a real capture, not a scene. A scene never
stands in for a figure. No stock icons, no emoji as icons, no decorative gradients or blobs.

## Sound

Sound is a part of this design system equal to its pictures. The site plays no sound today. A page that gains one
follows the sound steps of the `visualization` skill (`skills/visualization/references/sound.md`): a brief, a real
recorded source with its licence, a studio's treatment, measured against its references, heard by somebody who did not
make it, and passed by the sound gate and its test set.

Every sound the site plays has an entry in the showcase beside the pictures: a play button, its source and licence, its
brief, its measured picture (spectrum and level beside its references), the pages that play it, and the versions refused
before it and why. A page that plays a sound has a way to stop it, and never starts one on first paint.

## Brand

- The name is **foremAIn** in prose, with "AI" in the accent where it is set as a mark, and
  `foremain` in code: a command, a path, a package. **Checked** (`site/tools/src/brand.rs`).
- The full A2 mascot (the inchworm in a hard hat, `assets/brand/mascot-*.svg` and the hero wordmark)
  appears only in the home page hero and at the top of the README. Every other place uses the
  compact lockup, `assets/brand/lockup-light.svg` and `lockup-dark.svg`, which the header and footer
  draw. **Checked:** a logo file outside `site/assets/brand/`, or a reference to one, fails.
- The doctrine is **inchworm**, and only inchworm. Unschmuckify, the skills and the fun pack are tools
  and take-out modules.

## Page bar

A page passes when a newcomer can say in ten seconds what it shows; its first screen holds a real
picture of the thing; every heading states a claim; every internal name is explained where it first
appears or links to a public page that explains it; no source file or skill text is pasted in; every caption reads as plain sentences on its own, and the action
each picture shows, stated in one sentence, is what its caption and alt text say (a picture that
animates is checked at its end state and in reduced motion); it uses these components and tokens only;
nothing runs past the right edge at 390 px (**checked**); and it passes the unschmuckify
ui, documents and writing reviews.
