# Critique log: site/inchworm/index.html (inchworm sub-page)

Same loop as the main page: render rest frames (light and dark; 1440 and 390, then 900), read every image, fix at
the cause; then every transition frame as a contact sheet for the motion.

## Round 1: first draft of the worm (light and dark, 1440 and 390, rest frames)

| Item | Defect (class) | Fix |
|---|---|---|
| worm | a flat ribbon, not a body: no thickness, no rings (illustration reads as a line) | tube body: outline, fill, back stripe, spiracle line, a ring at each segment, head with eye and mouthparts |
| worm, rest frames | rests caught the worm flat, between pinches (caption does not match frame) | each inch rests on the arched pinch, over the defect |
| run | the worm ran off the stage edge in the end frame (clipped) | run ends inside the stage, head included |
| code | repaired line lost its indentation (code not readable as code) | rows keep leading spaces (`white-space: pre`) |
| file chips | fixed files looked the same as unfixed ones (status only in colour) | a tick on each fixed file |

## Round 2: light and dark, 1440 and 390, 8 rest frames

| Item | Defect (class) | Fix |
|---|---|---|
| worm, arch | a pointed inverted V; reads as a hairpin, not a looping caterpillar | arch profile `sin^0.7` (round top, steep sides) and the body drawn as a smooth curve through its segments |
| phone | stage boxes overlap the code card's bottom edge (overlap) | card 276 tall, delivery line at y 452 |
| phone | the "−" sign sits on the card's left edge (clipped) | code column moved to x 30 |
| code, strike | the strike runs through the line's indentation (mark on empty space) | strike starts at the first character |
| wide | about 30 units of empty space under the delivery line (empty space) | stage 800 x 446 |
| run end | head within 14 units of the stage edge at 390 (clearance) | run ends 24 units in (40 at 1440) |

## Round 3: light and dark, 1440 and 390, 8 rest frames

| Item | Defect (class) | Fix |
|---|---|---|
| phone | the pinch beam crosses the code text ("cut -c1-16", "is refused") (overlap) | beam drawn only in the wide layout; on the phone the defect row's red band carries it |
| page text | "harness" (checker: vocabulary) | "coding agent" |

Checked and clean: the arch is round at every inch; stage boxes clear the card; the tick, chip outline and row
bands agree on each step; `unschmuckify-writing/check` and `unschmuckify-ui/check-page` pass with 0 warnings on
the page and on the eight captions.

## Round 4: motion (light and dark, 900 and 390, every 0.25 s transition frame, contact sheets)

| Item | Defect (class) | Fix |
|---|---|---|
| run | none: stages turn green as the head passes, the trails stay attached to the tail, the run ends inside the stage | none |

Accepted: at the turn the worm fades out of the code card and back in on the delivery line instead of travelling
between them. A path between the two would cross the code rows.

## Round 5: figlint (697 frames; light and dark at 900 and 680; print at 691) and the sections at 1440, 900 and 390

| Item | Defect (class) | Fix |
|---|---|---|
| machinery table, 680 and print | six status cells 28 px wide holding 68-93 px tags (html-overflow, error): `width: 1%` still applied after the table stacks below 700 px | width reset to auto in the stacked layout (`site.css`; the main page's people table had the same rule) |
| doctrine table | the answer column inherited `white-space: nowrap` from `.mech` | `table.mech.pairs`: both columns wrap, 50 % each |
| file chips, print | 10.1 px printed (print-small-text, error) | chip text 14 in the wide layout (10.9 px printed) |
| code rows | text 3-5 units from its band (text-tight, text-clearance) | bands 16 units taller than the type, rows 31 apart (29 on the phone), card and stage resized to fit |
| ± signs | 4 units from the band's left edge (text-clearance) | code column at x 48 (36 on the phone) |

Confirmation (figlint, 697 frames): 0 errors, 2 warnings, both accepted:
- empty-space at step 1 (400 x 150 above the ground line): the headroom the worm's arch rises into at every inch.
- empty-space at steps 6-8 (the faded card above the delivery line): the card steps back while the worm runs.
