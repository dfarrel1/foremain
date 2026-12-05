# Illustrations, diagrams, figures and ASCII art

**Receiver:** a viewer who looks at the figure for a few seconds, often printed or on a small screen, and takes
away one message.

For how to build and check a figure, load the `visualization` skill. This file lists the habits to remove.

### 1. A topic as the title instead of the finding *(wastes time)*
- Bad: "Key lifecycle"
- Fix: "A restart always gets a new key"

### 2. Containment that contradicts the system *(confuses)*
- Bad: the network drawn inside the application layer that runs on top of it
- Fix: Draw the layer that carries traffic underneath the layer it carries. Check each box-inside-box against the real dependency.

A box inside a box means "is part of" or "runs inside". If that is not true, the figure teaches something false.

### 3. Labels in session vocabulary *(confuses)*
- Bad: boxes labeled "seam A", "lane 2", "the spine"
- Fix: boxes labeled with real component names: "PostgreSQL primary", "upload service".

### 4. Unreadable automatic layouts *(confuses)*
- Bad: an auto-laid-out graph shrunk to fit a page, with 5-point labels
- Fix: Fixed layout drawn for the target size; check the rendered image at its real size.

### 5. Decoration that means nothing *(confuses)*
- Bad: a progress-style bar or meter beside each item with no scale or legend
- Fix: Remove it, or label what it measures and its scale.

### 6. Colors without a role *(confuses)*
- Bad: one blue for selection, links and every button; red used for decoration
- Fix: One meaning per color, stated in a legend or obvious from convention. Status colors follow common expectations.

### 7. Colors with unwanted meanings for the audience *(confuses)*
- Bad: red and orange boxes in a figure for a military or security audience, where red can mean hostile or classified
- Fix: Use the audience's color conventions; show status with pattern or grey levels where color carries meaning.

### 8. Misaligned ASCII art *(cosmetic)*
- Bad: box edges that drift one column per row because of wide characters or tabs
- Fix: Monospace only, no tabs, single-width characters; check every row's length.

### 9. Whimsy that replaces content *(confuses)*
- Bad: an ASCII mascot and a slogan where a diagram of the system was asked for
- Fix: The diagram first. Decoration only if asked, and on topic.

### 10. Every detail in one figure *(wastes time)*
- Bad: thirty boxes and fifty arrows
- Fix: One message per figure. If the title needs "and", make two figures.

### 11. Order that does not match the text *(confuses)*
- Bad: a comparison figure with options left to right as A, B, C and the table below listing C, A, B
- Fix: Same order in the figure, the lists and the tables.

### 12. Missing or useless alt text *(wastes time)*
- Bad: `alt="diagram"`
- Fix: The whole message in one sentence with its key facts.

### 13. Dark mode and print never checked *(cosmetic)*
- Bad: black text on a transparent background that disappears in dark mode
- Fix: Check light, dark and print renderings before shipping.

### 14. Idioms in labels *(confuses)*
- Bad: a label "goes dark" or "the long pole"
- Fix: "loses connection", "slowest step".
