# Lessons behind the rules

Every rule in this skill exists because the opposite produced a defect in real
figures, explainers and printed documents. This file states each lesson as the
rule it left and where the toolkit enforces it.

## The five lessons

1. **Measure before placing; refuse to write what does not fit.** Measure text
   with metrics that cover every font a reader may have (the maximum across the
   stack, plus 6 percent), and use a generator that raises on a broken figure.
   This removes the largest defect classes at authoring time. In the toolkit:
   `figkit`, `font-metrics.json`.
2. **Check the render in every path the reader uses.** Light, dark, narrow,
   print, PDF fonts and every animation step each produce defects the others
   miss; source greps and single-width checks are unreliable. In the toolkit:
   `figlint` (themes, widths, print, frames), `pdfgate`.
3. **Budget figures from the print cap backwards.** Height limits per variant
   (slim 240, standard 300, at 760 wide) keep printed type legible; enlarging the
   cap only moves the problem into page counts.
4. **One design system per family, mapped onto fixed roles and measured.**
   Systems disagree on what amber, red, green and dashes mean; partial adoption
   reads as broken. In the toolkit: 19 roles, `tokens.py`, adopt for the whole
   family or not at all.
5. **Looking is part of the build, and so is ownership.** Critique rounds find
   what checks cannot (empty space, ambiguous labels, orphans, fake screens);
   warnings with no owner stay unfixed. In the toolkit: render, read, log; every
   warning fixed or justified in writing.

## Methods to keep

| Method | Where it lives |
|---|---|
| Measure text; refuse to write; compute geometry in code, never hand-type text coordinates | `figkit.py`, `patterns/` |
| Check in a real browser: both themes, two widths, every step, print | `figlint.mjs` |
| Render, then read the PNGs, in logged rounds | `render_png.mjs`, `critique-loop.md` |
| Inline SVG themed by classes and tokens; label halos (`paint-order: stroke`) | `viz-base.css` (`.halo`), `text(..., halo=True)` |
| Height caps per variant, from the print cap | `figkit.MAX_H` |
| Browser print plus machine checks of the PDF; a font stack that embeds cleanly | `pdfgate.py`; default stack Helvetica Neue / Helvetica / Arial |
| Semantic, honest color and line styles; planned things dashed; status as a word | `figure-grammar.md` |
| Titles state the finding; alt text states the whole message | `Figure(title, alt)` refuses a short alt; figlint `figure-no-alt` |
| A detailed figure plus a simplified companion | slim variant; `figure-grammar.md` |
| One source, several outputs, outputs never edited | build scripts; `explainer.page`, `figkit.page` |
| Reserved space: nothing jumps when later steps arrive | timeline formula rows; `animation.md` |
| Diagrams of real interface labels, never fake screens | `critique-loop.md` checklist |
| Thresholds calibrated on measured populations | `pdfgate` gap 0.40; figlint empty-space 0.16 |
| Fewer things, larger | `figure-grammar.md` |

## Rules against known failures

| Failure | Rule |
|---|---|
| Box sizes typed by hand, text sized afterwards; a blanket font-size bump moves the defect | Let figkit size boxes; never change sizes without re-layout |
| Figures too tall for the print cap | Respect variant height limits; split, or make an explainer |
| A font-stack change reflows every page; webfonts that cannot load | The stack is layout. Re-measure when it changes; no remote fonts offline |
| Contrast failures from colors chosen by eye, literals outside tokens, print overrides on selectors | `tokens.py check` in light, dark and print; classes only |
| The browser silently shrinks over-wide pages; print rules dead through specificity | figlint `print-too-wide`; `pdfgate --body-pt`; print styling on tokens |
| Labels overflowing at narrow widths | figlint at 680 px; `.fig.scroll` for figures that must keep their size |
| Fake or staged screenshots | Real crops from a clean session, cropped to the control, or a diagram of real labels |
| Mermaid failing silently (an error box shipped as a figure), unthemeable | No Mermaid for shared figures |
| Graphviz layout ignoring the page; warnings not failures | No automatic layout for shared figures |
| Prose in diagrams; dense many-item illustrations; over-detailed icons | At most five words per label; detail to the caption; plain icons; figlint `label-words`, `prose-in-box` |
| Raster figures pasted into decks; labels over a raster basemap | SVG only; numbered markers with callouts beside the map (`map_callouts`) |
| Type 3 fonts in PDFs (a page whose stack starts with `system-ui` embeds every font as Type 3) | pdfgate counts Type 3 from `pdffonts` |
| Headless browser hangs, leaving a stale PDF | `pdfgate build`: fresh profile, hard timeout, freshness check |
| Warnings orphaned between people | Whoever builds the figure owns its warnings |
| Hard-coded tool paths; stale previews | `pw.mjs` resolves Playwright; builds write outputs from source every time |
| 72 dpi proof renders hide clipped labels | `render_png` refuses a device scale under 1.5 |

## Defect classes, ranked, and what catches each

| Rank | Class | Caught by |
|---|---|---|
| 1 | Text too small, on screen or in print | figkit `MIN_SIZE`; figlint `small-text`, `small-authored`, `print-small-text` |
| 2 | Text crossing a box edge or not fitting | figkit clearance; figlint `text-crosses-box`, `text-clearance`, `text-tight` |
| 3 | Arrow wrong: through text, short, no head | figkit `connect`; figlint `line-through-text`, `arrow-short`, `arrow-no-head` |
| 4 | Page layout: overflow, shrink, breaks, page count | figlint `html-overflow`, `print-too-wide`; pdfgate pages, gap, blank, size, `--body-pt` |
| 5 | Wrapping: orphans, broken names, unbalanced siblings | figkit balanced wrap; figlint `orphan`; `text-wrap: pretty`; looking |
| 6 | Contrast and dark mode | `tokens.py` (light, dark, print); figlint `low-contrast`, `svg-low-contrast` |
| 7 | Empty or unbalanced space | figlint `empty-space` (largest empty rectangle); looking |
| 8 | Prose or too many items in the drawing | figlint `label-words`, `prose-in-box`; pattern item limits |
| 9 | Fonts: Type 3, unloadable webfonts, reflow | pdfgate `type3`; figlint `remote-resource`; `measure_fonts` per stack |
| 10 | Screenshot hygiene and fake screens | looking (critique checklist) |
| 11 | Renderer failing silently | no Mermaid or Graphviz; pdfgate freshness check |
| 12 | Stale or wrong copy delivered | build from source; deliver the file the build just wrote |
| 13 | Labels over raster or canvas | SVG text only; canvas needs a DOM label overlay (`animation.md`) |

## Calibrating a check

Raise or lower a threshold only against a fresh measurement on a population of
known-good figures: the check should raise no errors on them, and every warning
it raises should be explained. Then confirm it still fires on deliberately bad
cases (a two-item and a nine-item pattern, an empty test figure).
