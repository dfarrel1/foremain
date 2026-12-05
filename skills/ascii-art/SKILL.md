---
name: ascii-art
description: "Draw text pictures that render correctly in every terminal and are checked before anyone sees them: ASCII art on fun cards, and box-and-arrow systems diagrams in Markdown code blocks, READMEs, design docs, PR text and chat replies. Use before drawing or editing any text picture, any diagram made of characters (boxes, arrows, trees, timelines, layouts), any card's art; when a text diagram looks misaligned; and before reporting such a picture as done. A picture that still fails after real effort is reported as FAILED with the validator output, never as best effort."
---

# ASCII art and text diagrams

A text picture is a grid. It is right only when every character takes one
column in every terminal, every stroke sits where the plan put it, every label
sits in its own lane, and the drawing shows what its caption says.
`foremain ci ascii-art` checks the first three; you check the last by reading it.

## 1. Plan the grid before drawing

Write the plan down (in your head or a scratch file) before the first character:

- **Width and height.** Card art: at most 56 columns, about 8 lines. A diagram
  in a document: at most 100 columns.
- **Every vertical's column.** List each box side, plate, axis and vertical
  arrow with its column number. Every row that crosses it puts `|` in that
  column, or nothing.
- **Every label's lane.** A lane is a row range, or a column range, that no
  stroke crosses. Labels never sit on a line, never touch a `|`, never share a
  lane with another label.
- **Boxes in a diagram.** Boxes in one column of the layout have the same
  width; labels are padded inside (`| server |`, never `|server|`).
- **Flow.** One direction per diagram where possible: left to right, or top to
  bottom.

## 2. Draw with one-column characters only

Plain printable ASCII: space to `~`. Nothing else.

| Need | Use | Never |
|---|---|---|
| Box | `+---+` `|   |` `+---+` | `┌─┐ │ └─┘` (box-drawing: 1 or 2 columns depending on the terminal) |
| Arrow | `-->` `<--` `|` then `v`, `^` then `|` | `→ ← ↑ ↓ ▶ ▼` |
| Point, node | `o` `*` `@` `#` | `● ○ • ·` |
| Bar, level | rows of `#` and spaces, a scale in digits | `▁▂▃▅▇█ ░▒▓` |
| Greek, math | words or ASCII (`lambda`, `pi`, `<=`, `!=`, `sqrt`) | `λ π ≤ ≠ √ ²` |

No tabs. No trailing spaces. Emoji never.

Diagram connectors run only along rows and columns. A horizontal line or arrow
starts and ends on a box edge (`|` or `+`), or on an arrow head that touches
one; a vertical line starts and ends on a `-` or `+` edge. A `+` corner has a
horizontal edge beside it and a vertical edge above or below it. A label for a
connector goes above, below or beside it, never inside the line:

```
   request
+--------+      +--------+
| client |----->| server |
+--------+      +--------+
                    |
                    v
               +--------+
               |  disk  |
               +--------+
```

## 3. Run the validator

```sh
foremain ci ascii-art --as card art.txt        # one card picture
foremain ci ascii-art --as diagram picture.txt # one diagram
foremain ci ascii-art docs/ README.md          # every picture block in Markdown files
printf '%s\n' "$PICTURE" | foremain ci ascii-art --as diagram -
foremain fun check                              # every card in every pack
```

Markdown blocks fenced with no language or `text`, `txt`, `ascii`, `diagram`,
`plain`, `plaintext` are pictures. A block holding a box meets every rule; any
other picture block (a tree, a listing, a screen) meets the lane rule: columns
of text line up.

Each finding is `path:line:col: rule: detail`:

| Rule | Means | Fix |
|---|---|---|
| `width` | A character is not one column in every terminal | Replace it with ASCII (table above) |
| `tab`, `trailing-space`, `too-wide` | Layout depends on the terminal, or overflows | Spaces; trim; shorten |
| `drift` | A vertical stroke moves one column between rows | Put it back in its planned column |
| `label-touches-stroke` | A word touches a `|` | Leave a space |
| `label-crosses-stroke` | A word sits in a stroke's column | Move the word to its own lane |
| `lane-drift` | A column of text starts one column off its neighbours | Line it up |
| `corner` | A `+` is missing an edge | Close the box, or line the edge up |
| `open-line`, `open-vertical` | A line ends in the open (often a label cut it) | End it on a box edge; move the label off the line |
| `arrow-head` | An arrow head does not touch a box edge | Extend the shaft to the edge |

A fun card that fails is withheld from `foremain fun` and lens until fixed.

## 4. Look at it

Print the picture in a monospace terminal and read it against its caption or
the text around it. The validator cannot tell whether:

- the drawing shows what the text says (the right thing, not a nearby idea);
- arrows point the right way, and each label names the part beside it;
- a chart's shape still reads (heights, order, scale);
- the joke or point of the original survives a redraw.

If it does not, go back to step 1.

## 5. Report

Done means: the validator prints `no findings` and the picture shows what its
text says. Say so, with the validator's last line.

If after real effort a picture still fails, report **FAILED**, paste the
validator output, and say which rule you could not meet and why. For a card,
remove its art and keep its text rather than ship a broken drawing. Never report
a failing picture as best effort, close enough, or done.
