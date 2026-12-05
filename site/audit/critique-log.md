# site/audit critique log

The page: `site/audit/index.html`, on the site design system (`../design/system.css` first, then `audit.css`, tokens only), with `audit.js` (the character picker). Every number on it comes from `data/example.json`, one run of `foremain audit --json --now 2026-12-05T13:00:00Z` on the maintainer's laptop (28 Nov to 5 Dec 2026); `data/terminal.json` holds the terminal output of the same run at 72 and 44 columns. Three strings in the capture were changed to what the committed code prints: two plurals ("replys", "commit or pushs") and the polling finding's command, which now names `foremain wait`; no number was changed. The generator that writes the page from the capture is kept outside the tree, as the other pages' generators are. The scenes are `scenes/<character>/<scene>-scene.webp` and `-fix.webp`, one take picked per cell, 1000 px wide; the character sheets are `characters/<name>.webp`. Screens read at 1440 and 390 px, light and dark, first screen and full page, rendered headless on the build machine.

## Scenes checked against their briefs

Every result was compared with the brief it was asked for, not with whether it looked fine.

| Scene | Drift found | What was done |
|---|---|---|
| Code the agents wrote (toilet) | Fresh sat on a chair beside the toilet; the brief put the character on it | Redrawn for all five as the geyser scene: a small robot coding agent on the toilet seat, the character beside it holding a "one function" note; fixed, the robot hands over one page |
| Tests weakened, fixed | A second copy of the character sat in the bin where the cardboard scoreboard prop belonged | Redrawn for all five: the prop is a flat board, one character in the scene |
| Several fixed scenes of the new characters | Character-sheet poses (two or three copies of the character) | The other take used: Patience's Jenga fix, Zenthrax's quicksand, Rube Goldberg and fire fixes, his Jenga and vending scenes |

## Round 1 (on the design system)

| Item | Defect | Fix |
|---|---|---|
| Terminal frame | The design system's `.stage-head .size` span picked up the page's own big-number class and printed the window in 28 px red | The page's number class is `.amount` |
| Cast section | `foremain audit --character fresh --image week.png` broke inside `--image` | `nw` on the command |
| Classes with a scene missing for one character | Shown with no picture | A class shows its pictures only when every character has both; the scenes still being drawn are listed in the PR |

## Checks

No sideways scroll and nothing past the right edge at 1440, 1280 and 390 px in either scheme; site/tools `check` style rules (colours and fonts from the system, the system first, a neutral mark on every raster scene and sheet) with `audit/` off the pending list.
