# The critique loop

Most figure defects are found by looking, not by a checker: orphans, empty bands, ambiguous
labels, crowded titles, a fake screen. So looking is part of the build, in rounds, logged.

## Each round

1. Build from source (never hand-edit an output).
2. Gates: the build itself (figkit refuses), `figlint`, `tokens.py check`, `pdfgate` when there is a PDF.
3. Render: `node scripts/render_png.mjs --print --sheet <files>` (light and dark, 900 and 680 px, the print
   layout, every explainer rest frame; add `--frames all` for transitions).
4. Look at every PNG at full size (an agent that reads images opens each file; otherwise a person looks). Then go through the checklist below, one class at a time.
5. Log the round (template below). Fix every defect at its cause: the layout, the copy, or the pattern.
   If the fix belongs in a pattern or in figkit, fix it there so the next figure does not repeat it.
6. Repeat until a round finds nothing. The final round is a confirmation round and is logged too.
7. Sound has rounds of its own: measured against its brief, then heard one sound a file beside its references by somebody
   who did not make it, on headphones and on a phone speaker. Its defects go in the same log (checklist below).

## Checklist: defect classes no checker catches (or catches only partly)

| Class | Look for | Usual fix |
|---|---|---|
| Empty space | a region with nothing in it, a box much larger than its text, a band of white between title and content | tighten the layout, move the note up, use the slim variant, or reserve the space on purpose (say so) |
| Prose in the drawing | a label longer than about five words, a sentence inside a box, an edge label with a clause | move detail to the caption or the dated note |
| Ambiguous labels | a number with no unit, two rings labeled without saying which is which, "it" or "this" | say what it is: "inner: TLS", "4 on day 5" |
| Orphans and unbalanced wraps | one word alone on a line; a heading that wraps while its siblings do not; a name broken at a hyphen | shorten, balance, or use a no-wrap span for names |
| Crowded or detached labels | a bracket label touching the title; a label nearer the wrong object | add room in the pattern, not by nudging |
| Fake screens | a mock window, a drawn UI, a screenshot of a test account, a half-cut control | a diagram of real interface labels, or a clean crop of the real control |
| Color meaning drift | red for something that is not a hazard; two accents; status shown only by color | one accent; status as a word; red only for hazard |
| Density | many small repeated items; decorative icons | fewer things, larger, with a label saying what they stand for |
| Motion | a jump (layout shift) between steps; an element vanishing and leaving a hole; two things changing at once; a caption that does not match its frame | reserve space; replace in place; one change per step; check rest frames against captions |
| Print-only | an instruction that makes no sense on paper; a formula broken across lines; a figure split across pages | hide screen-only text; non-breaking spaces in formulas; break-inside: avoid |
| Harsh or metallic sound | a bite between 2 and 5 kHz; a ring that stays after the sound; a hollow comb | remove the narrow boost; take away any delay under 30 ms over the dry sound; a recorded room instead of a made one |
| Muffled or crushed sound | a sound that lost its top; grit, steps, digital edges | go back to the uncompressed source; compress once, at the end |
| Sound that drowns or vanishes | a sound over the voice; a sound lost under the music | set its level against the voice and the music; louder means less around it |
| Sound out of step | a sound before or after its event; one that keeps playing when the reader stops | tie it to the frame of its event; stop it with the pause and the scrub |

## Log template (`critique-log.md` beside the work)

```markdown
# Critique log: <work>

## Round N: <what was rendered> (<themes>, <widths>, print?, frames?)
| Item | Defect (class) | Fix |
|---|---|---|
| figure-name | "Credentials issued" wraps while siblings do not (unbalanced wrap) | label shortened |

Gates: figkit ok; figlint <files>: E errors, W warnings; tokens: P pairs, F failing; pdfgate: <result>.
Accepted (with reason): <warning> - <why it is correct as drawn>.
```

A warning is accepted only with a reason a reader can check ("the empty block at step 1 is the ring's
reserved space; filling it would make later steps jump"). "Looks fine" is not a reason.
