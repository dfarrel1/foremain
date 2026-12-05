# site/audit critique log

The page: `site/audit/index.html` with `audit.css` and `audit.js` (the character picker). Every number on it comes from `data/example.json`, one run of `foremain audit --json --now 2026-12-05T13:00:00Z` on the maintainer's laptop (28 Nov to 5 Dec 2026); `data/terminal.json` holds the terminal output of the same run at 72 and 44 columns. Two words in the captured text ("replys", "commit or pushs") were corrected to the plural forms the committed code prints, and the polling finding's command was updated to `foremain wait`, which landed after the capture; no number was changed. The generator that writes the page from the capture is kept outside the tree, as the main page's figure generators are. The scenes are `scenes/<character>/<scene>-scene.webp` and `-fix.webp`, one take picked per cell; the character sheets are `characters/<name>.webp`. Screens read at 1440 and 390 px, light and dark, first screen and full page.

## Round 1

| Item | Defect | Fix |
|---|---|---|
| Big numbers | "6% of tokens · $296 API-equivalent" at 30 px broke inside "API-equivalent" | The number large, its unit small (`.size small`) |
| Measured, Fix, Change | Wrapped lines ran under the label | Label and text in a two-column grid; one column under 640 px |
| Hero facts | `--json` broke across two lines | `white-space: nowrap` on the flag |

## Round 2

| Item | Defect | Fix |
|---|---|---|
| After-the-fix picture | Shrank to 80 px: the figure's `fix` class picked up the new grid rule for Fix lines | Figure classes renamed `now` and `after` |
| The rest | Listed "Destructive commands attempted 376" beside the habit "Destructive commands 164", two counts of one thing by different rules | The page's rest list follows the command's: the habit only |
| The rest | "0m of agent time" for a few seconds | `<1m`, as the command prints |
| Habits heading | Read as a footnote at 18 px | A section heading |

## Round 3

No sideways scroll at 1440 or 390 px in either scheme. unschmuckify checkers: check-page PASS (0 fail, 0 warn); check-doc PASS; check (writing) failed four captions as staccato fragments ("One conversation. All week. Still sinking."), rewritten as one clause each, then PASS with two warnings accepted: "DROP" is the SQL keyword the habit counts, "KC" is part of KC Green's name.
