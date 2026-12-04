# site/audit critique log

The page: `site/audit/index.html`, one self-contained file. Every number on it comes from the capture in `site/audit/data/` (the two weekly receipts as `audit.v1` JSON, the terminal receipt at 72 and 44 columns in one JSON file, and the measured run times); the generator that writes the page from them is kept outside the tree, as the main page's figure generators are. The capture is the receipt of our build machine (27 Nov to 4 Dec 2026, `foremain audit --now 2026-12-04T18:00:00Z`). Screens read at 1440, 900 and 390 px, light and dark, full page and per section.

## Round 1

| Item | Defect | Fix |
|---|---|---|
| Hero receipt | The torn top and bottom edges did not render: the CSS mask on the `pre` had no effect | Torn edges drawn by `::before`/`::after` zigzags on a wrapper `.paper`, so the scrolling `pre` does not clip them |
| Hero, second command | The curl URL broke mid-word ("inst / all.sh") at every width | `<wbr>` after each slash; `overflow-wrap: break-word` instead of `anywhere` |
| Hero caption | ISO dates (2026-11-27) beside a receipt that says "27 Nov – 4 Dec 2026" | Dates written out the way the receipt writes them |
| Lines table, "Our week" | " · $426" fell onto its own line | One measure per line |
| Private, caption | "29.669 s": an unrounded number | Rounded to one decimal, from the re-measured runs |
| 30 seconds, table | Three runs measured at different moments under different load read as if the bare binary were slower than npx | All three re-measured back to back, twice each; both runs shown, with the load average stated |
| Week chart | The near-zero "Failing command re-run unchanged" row put its value label on top of its own row label | Row dropped from the chart; its two values stated in the caption |

Checks: no sideways scroll at 1440, 900 or 390 px in either scheme.

## Round 2 (preview published: version 1796410435-8fff)

| Item | Defect | Fix |
|---|---|---|
| Hero receipt at 390 px | The receipt scrolled sideways and hid its time and dollar columns, the numbers the page is about | Phones get the CLI's own narrow layout, captured from the same run at 44 columns; this exposed CLI defects (lines past the width, double gaps for empty columns), fixed in `render.rs` with a test that every line fits at 44 and 60 columns |
| Week chart at 390 px | The 760-wide drawing scaled to about 7 px text | A second drawing for phones, 360 wide, labels above each line |

## Round 3

| Item | Defect | Fix |
|---|---|---|
| Phone receipt | Still clipped by four characters at 390 px | The receipt's two-space terminal margin removed on the page; 12 px fits at 390 px (at 360 px it scrolls within its own box by 23 px) |
| Narrow chart | When a value fell ("Stuck at a usage limit"), its number sat beside the hollow previous-week dot | The value moved to the end of the row label |
| Wide receipt at 1440 px | Its longest line overflowed the box by 8 px | 12 px type, 16 px padding |
| Checkers | unschmuckify-ui: 4 FAIL (text under 12 px in two places, 26 spacing values) | Spacing on a 4, 8, 12, 16, 24, 32, 48, 64 scale; no text under 12 px; type sizes down from 21 to 12 |

## Round 4

| Item | Defect | Fix |
|---|---|---|
| First screen at 900 px | One column put the facts list between the commands and the receipt, so no receipt in the first screen | Grid areas: pitch, receipt, facts on one column; pitch and facts beside the receipt on two |
| Big number | "$3 , 796" in the monospace font | Sans font with tabular figures |
| 1440 px | Extra gap above the facts list | Row gap 24 px, no top margin on the list |

Checks after round 4: no sideways scroll at 1440, 900 or 390 px in either scheme; every receipt box fits at 390, 900 and 1440 px; unschmuckify-ui PASS (0 fail); unschmuckify-writing PASS (0 fail).

Accepted warnings, with reasons:
- too-many-colors (59 values): the shared token block of `site/assets/site.css` (light, dark, print, sixteen terminal colours), copied verbatim so both pages read as one site.
- gradient-soup (4): two draw the site plan's grid (the house hero background), two draw the receipt's torn edges. None is decoration over information.
- too-many-type-sizes (12): the two heading sizes are `clamp()` ranges the checker counts as separate values; the rest are body, small, monospace receipt and command, and the two big numbers.
- label-collision (3): the wide and the narrow chart carry the same labels; only one of the two is displayed at any width.
- unschmuckify-writing undefined-acronym on the operator-type names (THE PEN PAL and so on): they are names printed in capitals by the receipt, not acronyms. "harnesses" is foremAIn's term for agent programs throughout its docs.
