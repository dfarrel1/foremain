# site/skills critique log

The pages: `site/skills/index.html` and one page per skill, with `skills.css`. Each skill page's hero is a
hand-laid SVG on the design system's tokens, drawn in two layouts (wide, and narrow under 820 px), animated
with CSS keyframes; with reduced motion each figure rests in its final state. Frames were rendered headless
at several points of each animation, at 1100 and 390 px, light and dark; whole pages at 1440 and 390 px,
light and dark, with motion reduced. The generator that writes the figures and pages is kept outside the
tree, as the other pages' figure generators are.

## Round 1: the figures alone

| Figure | Defect | Fix |
|---|---|---|
| merge-train | Empty band above the siding; the rebase box far from the car it describes | Figure 50 units shorter; the bus's MERGE SLOT and SLOT FREE posts fill the corner; the box sits on the siding |
| merge-train | Car 5 parked on the siding's switch | Cars 104 wide; the siding leaves the main line at x 200 |
| closeout | A large empty area above the bins once the chips had flown | The check names drawn as a row, each with its status dot, and the chips start under them |
| memory | Two index hooks ran past the card; the budget bar overlapped its caption | Hooks shortened; the bar moved under the cap line's two captions |
| memory (narrow) | The recalled file's name ran off the right edge | The name on two lines |
| handoff | "fired once" covered the marker's title; a time-axis label clipped at the right | Tag moved into the title row; label shortened |
| reviewer | Findings drawn on top of each other after ranking | Keyframes with no transform at a stop interpolated toward the next stop's offset; every stop now carries the last transform forward |
| reviewer | "no code" collided with the requirement text | The requirement renamed "log retries"; the tag sits at the chip's right end |
| team-lead | Items read "passes" while still failing in their lanes | Each item is "fails" until its pass time, then turns green with the proof's slot |
| team-lead (narrow) | The remaining count overlapped slot 6 | The count moved beside the lead, top right |
| visualization | Defect labels printed over the figure they describe | Numbered markers only; the gate rows name the errors |
| design-work | The flag outline's fill hid the draft line it flags | Outline with no fill |

## Round 2: whole pages

| Item | Defect | Fix |
|---|---|---|
| Index | Miniatures with their text hidden read as empty wireframes | Two columns, each miniature with its labels and its animation |
| All heroes, reduced motion | Elements that end hidden showed at rest: the deleted key file, all seven count digits, the draft lines under their rewrites | Each animation's state at 90 percent of its cycle is written out as the reduced-motion state |
| handoff | Session 1 and the marker rested at 40 percent opacity, under the contrast floor | Both rest at full opacity; the dimming happens during the break only |
| merge-train, static | Without motion the siding showed nothing of the rebase | A dashed outline of car 3 on the siding, labelled "#3 rebased" |
| Mechanics | `FOREMAIN_CLOSEOUT_PROTOCOL=off` ran past its column | Long words break |
| Where it lives, 390 px | The term column took the width and squeezed the links to one letter a line | One column on a phone |

## Round 3: the editor's caption read

| Item | Defect | Fix |
|---|---|---|
| visualization gallery | The seed-library figure's alt text named five steps; the image has six, the last two "Volunteers sort" and "Back in cabinet" | The alt text lists the image's six steps |
| team-lead | Item 5 rose through the "hidden by 5" placeholder for item 6 | The placeholder leaves before item 5 moves; item 6 appears once 5 has passed |
| team-lead | The caption's "a fix with only a unit test does not move the count" showed only mid-animation | Once item 2 passes, a note under it stays: "sent back once: unit test only" |
| closeout | The stamp turned Clean at 15 s of a 20 s cycle, after most readers had looked away | A 14 s cycle: sorted by 3 s, NOT CLEAN at 3.3 s, Clean at 6 s and held; the reduced-motion still is the Clean end state |

## Gates

`site/tools check`: passes (design system, brand, nav, numbers, every page at 1440 and 390 px light and dark).
A contrast pass with the site check's own rule over the skill pages, light and dark, 1440 and 390 px: no
text under 4.5:1 (3:1 for large text). `foremain ci no-personal`: no finding under `site/skills/`.
