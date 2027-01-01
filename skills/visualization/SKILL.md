---
name: visualization
description: "Make illustrations, diagrams, figures, charts, and animated or interactive explainers in the style of 3Blue1Brown, and the sound that goes with them, to a high, checked standard, in a provided design system or a measured default. Use when asked for a diagram, illustration, figure, chart, graph, infographic, architecture or process picture, timeline, comparison graphic, explainer, animation or explorable demo, or any sound, voice or music for one; when asked to illustrate a document, report, deck or page; when a figure in an existing document looks wrong (overlaps, clipped text, tiny labels, bad dark mode, a PDF that prints badly); and before writing the first line of SVG, figure code or animation code."
---

# Visualization

Figures that are measured before they are drawn, checked in a real browser in
every way a reader sees them, and looked at before delivery. `references/lessons.md`
explains the reason behind every rule below; read it once.

## The toolkit

The figure toolkit (`scripts/`, `patterns/`, `templates/`, `examples/`) is
designed, not built: no copy of it ships with this skill. Steps 1 to 5 name its
files (`patterns.*`, `scripts/figkit.py`, `scripts/figlint.mjs`,
`scripts/pdfgate.py` and others) for the day it exists. Before running any of
them, check that the file is there (`ls scripts/figkit.py` where the toolkit
would be unpacked). When it is not, run none of them; instead:

| Step | Without the toolkit |
|---|---|
| 1. Start from a pattern | Take the form from the table in step 0 and lay it out by hand to `references/figure-grammar.md` |
| 2. Design system | Read the page's own CSS custom properties, or write a small measured palette as `references/design-systems.md` describes |
| 3. Build | Hand-laid SVG with measured text and CSS-variable colors; charts with numbers taken from the data |
| 4. Gates | Check overlaps, clipped text, text size, contrast in light and dark, and print by hand, by the checklist in `references/critique-loop.md` |
| 5. Look | Open the page in a browser in light and dark at 900 and 680 px, or render it with the headless browser you have, and look at every view |
| Sound | Measure by hand with the tools you have (a spectrum and a loudness meter), listen beside the references, and keep the rules of `references/sound.md` |

The rules of every step, and its references, apply either way.

## 0. Decide the form, and state the finding

Before drawing anything, write two sentences:

1. **The finding**, as the title: "A restart always gets a new key", never "Key
   lifecycle". If it needs "and", it is two figures.
2. **The alt text**: the whole message in one sentence, with its key facts.

Then pick the form from the question the reader is asking:

| The reader asks | Form | Start from |
|---|---|---|
| In what order? Who does what next? | Process line | `patterns.process_line` |
| What is inside what? Which layer wraps which? | Layers | `patterns.layers` |
| What is inside the boundary; what happens if it is cut? | Enclosure | `patterns.enclosure` |
| Who decides, and between which options? | Fan-out | `patterns.fan_out` |
| What changed? | Before / after | `patterns.two_state` |
| When? | Timeline | `patterns.timeline` |
| Which option is better, on what? (up to 7 rows) | Matrix; more rows is an HTML `<table>` | `patterns.matrix` |
| What sits on what? | Stack of tiers | `patterns.stack` |
| Where? | Schematic map with numbered markers | `patterns.map_callouts` |
| How does it scale? One structure against another? | Hub against mesh, or a chart | `patterns.hub_vs_mesh`, `annotated_chart` |
| How much, how fast, what trend? | Annotated chart | `patterns.annotated_chart` |
| How do several things compare over time? | Small multiples on one shared scale | `patterns.small_multiples` |
| How does it change, step by step? | Animated explainer | `examples/proof/build_pairs_explainer.py` |
| What happens if I change this? | Interactive explorer (sliders, drag) | `templates/explorer-template.py` |
| What does it look like, physically? | Illustration (isometric, or a hand-laid scene) | `references/figure-grammar.md` |

Detail and edge cases: `references/form-by-question.md`.

If the work makes any sound (an effect, music, a voice, a room), the sound is decided here too, with a brief of its own
beside the finding: what it is, what the listener should feel, where it sits, two or three real recordings to measure it
against, and what it must never be. From here on it goes through every step as the pictures do: `references/sound.md`.

## 1. Start from the nearest pattern, never a blank canvas

A figure started from scratch typically takes several critique rounds to get
right; the patterns carry those rounds' decisions (pitch, gaps, wrap rules,
height budget, what to do at 9 items).

1. Open `patterns/README.md` and pick the nearest pattern.
2. Copy its call, change the labels and data, run it. A pattern either builds a
   checked figure or refuses with what to do instead (split, shorten, use a
   table). A refusal is information, not an error to route around.
3. Only then extend, with primitives from `scripts/figkit.py` (box, row, column,
   connect, fan, band, zone, node, curve, cut, grid, note). When the same shape
   will recur, extend a pattern in `patterns/patterns.py` and add its worst cases
   to `patterns/test_patterns.py`.

For animated and interactive work, `references/exemplars-public.md` lists the
public techniques worth taking.

## 2. Design system: detect, adopt, or create

- **Provided** (named by the person, or the repo has a design-system doc or a
  CSS file with custom properties): `python3 scripts/tokens.py detect <path>`,
  read the system's own docs as canon, confirm the proposed role map by hand, then
  `tokens.py check <css> --map map.json`. Re-measure fonts for its stack. Adopt it
  for the whole family of outputs, or not at all.
- **None provided, a one-off figure**: the bundled default (`templates/viz.css`).
  It is measured; do not change colors by eye.
- **None provided, a document family or more than three figures**: create a
  minimal measured system from `templates/design-system-starter.md` and
  `tokens.py generate spec.json --fix`, and write it down once.

A design system names its sounds as it names its colors: the set of sounds, the loudness of each against the voice and
the music, the room they are heard in, and what they must never be (`references/design-systems.md`, "Sound").

Every figure color is one of 19 roles (ink, quiet, rule, line, paper, panel,
accent, accent-soft, on-accent, good, warn, info, crit, mute, each status with a
-bg). Figures use classes only, never literal colors, so light, dark and print
all follow from the tokens. Procedure: `references/design-systems.md`.

## 3. Build

- **Static figures**: figkit (the patterns are figkit). Hand-laid SVG, measured
  text, CSS-variable tokens. No Mermaid, Graphviz or GUI diagram editors for anything shared:
  they fail silently, cannot follow tokens or dark mode, and ignore the page.
  Grammar: `references/figure-grammar.md`.
- **Charts**: `scripts/chartkit.py` (honest scale, numbers from data, source and
  date required). What is enforced: `references/charts.md`.
- **Animated explainers**: `scripts/timeline.js` (eased tweens, draw-on, formula
  highlighting, a scrubbable timeline, keyboard control, reduced motion, a print
  key frame) and `scripts/explainer.py` to wrap it into one self-contained page.
  Prefer SVG over canvas so text stays checkable. Rules and API:
  `references/animation.md`.
- **Page or document**: `figkit.page()` for figure pages; deliver one
  self-contained HTML file (CSS and JS inline, no remote fonts or CDNs unless the
  person allows them). PDF with `scripts/pdfgate.py build`; rules in
  `references/print-and-pdf.md`.
- **Sound**: a step of its own, after the pictures. Real recordings or sampled real instruments, at least 48 kHz and 24
  bit, with a licence that allows the use; a room from a recorded room; every echo softer and darker than the one before;
  no delay under 30 ms over its own dry sound; no narrow boost between 2 and 5 kHz; compressed once, at the end. Nothing
  made from noise or oscillators stands in for a real thing. Rules: `references/sound.md`.

## 4. Gates: zero errors before delivery

Run every gate that applies. Zero errors is the bar. Every warning is fixed or
justified in writing in the critique log. Never weaken a check or a threshold to
pass; fix the figure.

| Gate | Command | Catches |
|---|---|---|
| Construction | the figkit or pattern build | overlaps, clearance under 8, text off canvas, arrows off target, text under 13 units, height over budget |
| Browser lint | `node scripts/figlint.mjs <files>` | the same in a real browser, light and dark, 900 and 680 px, print; every explainer rest frame and transition frame; contrast; small text; overflow; alt text; orphans; prose in boxes; empty space; remote requests; undefined CSS variables |
| Tokens | `python3 scripts/tokens.py check <css> [--map]` | every role pair in light, dark and print |
| PDF | `python3 scripts/pdfgate.py build page.html -o x.pdf --pages N --size letter` | Type 3 fonts, page count, page size, blank pages, bottom gaps, punctuation starting a line |
| Patterns | `python3 patterns/test_patterns.py` | after any change to figkit or a pattern |
| Sound | the sound gate of `references/sound.md`, run against its test set first | harshness between 2 and 5 kHz, a metallic ringing tail, a comb from a short delay, clipping and crushing, level against the voice and music, key and beat; in every state an interactive piece plays it in, and in the changes between them |

The sound gate is a gate only once it agrees with the person's ear: it must refuse every sound they refused and pass
every sound they liked, and each new refusal joins its test set the day it is made.

## 5. Look, in rounds, and log it

Gates do not catch everything; most defects are found by looking.

1. `node scripts/render_png.mjs --print --sheet <files>` (light and dark, 900 and
   680 px, every explainer rest frame; `--frames all` for transitions), at a
   device scale of at least 1.5.
2. Look at every PNG at full size. An agent that can read images opens each
   file; otherwise a person looks. List defects by class using the checklist in
   `references/critique-loop.md`.
3. Fix, rebuild, re-gate, re-render. Repeat until a round finds nothing.
4. Keep `critique-log.md` beside the work: one table per round (item, defect,
   fix), the gate results, and every accepted warning with its reason.
5. Sound is listened to in rounds too, one sound a file beside its references,
   by somebody who did not make it, on headphones and on a phone speaker; only
   then does the person hear it, one file with one sentence on what to listen for.

## 6. Deliver

- One self-contained HTML file (and a PDF when asked), built from source; never
  hand-edit an output.
- Report the gate results, the number of critique rounds, and anything accepted
  with its reason.
- Every sound gets its entry in the showcase beside the drawings: a play button,
  its source and licence, its brief, its measured picture, where it is used, and
  the versions refused before it and why.
- If the page is published through a harness, that harness's page rules apply
  too.

## References

`references/`: form-by-question.md, figure-grammar.md, design-systems.md,
charts.md, animation.md, print-and-pdf.md, critique-loop.md, lessons.md,
exemplars-public.md, sound.md.
