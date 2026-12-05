# Setup page: critique log

The page leads with one map of the whole setup, then the first day as numbered steps, the three rules, and one
card per area with its illustration, three short lines and the commands behind a disclosure. The illustrations
are hand-laid isometric SVG inline in the page; every colour is a `site.css` token or a `color-mix` of two.

| Round | Where | Defect | Fix |
|---|---|---|---|
| 1 | map | Lines ended short of the objects they joined; the cloud host's name sat on a line | Lines run between object anchors, trimmed at each end; names placed beside their objects |
| 1 | map | The laptop's screen faced away from its keyboard | Screen stands on the back edge and faces the keyboard |
| 1 | cards | Grounds ran off the canvas; labels crossed ground edges | Grounds sized inside each canvas (checked by the builder); every label on a paper plate |
| 1 | map | 90 px of empty canvas above the drawing | View box starts at the drawing |
| 2 | first day | Seven columns at 1440 px broke the install command into a narrow column | Four columns in two rows, the eighth tile says what you have at the end |
| 2 | first day, 390 px | The install command forced the page 230 px wide; `--apply` split at its hyphens | Commands may break anywhere except inside a flag |
| 2 | cards, 390 px | `site.css`'s `.card` padding inset the figures | The page uses `site.css`'s card with no inner padding around a figure |

Checked at 1440 and 390 px, light and dark: no sideways scroll; the map scrolls inside its frame on a phone.

## Editor review of PR #36

| Item | Change |
|---|---|
| Nine repeated "agent can / cannot / left to you" blocks | One table, one row per area, under "Every grant is narrow enough to hand to an agent"; the cards keep two lines and the commands |
| Lead with the boundary figure | The map sits in the hero, under the title, in the first screen |
| Prior work for accounts | The identity section of `docs/setup/github.md` follows dots' MULTI-GIT-USERS.md: identity by folder, SSH host aliases, `gh` checked per owner, no wrapper |
| Design system | Built on `site/design/system.css` components (intro, block, flow, cmd, cards, drill, stack tables, fig); the illustrations take every colour from its tokens through `light-dark()` and `color-mix()`; the page is off `style::PENDING` |
| Light and dark | Every picture is inline SVG on the tokens, so each scheme draws its own; the home tile is rendered in both (`assets/tiles/setup.jpg`, `setup-dark.jpg`) |
