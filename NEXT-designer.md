# The start page and its first exercise: where it stands

Nothing is online. The page and the exercise are under site/start, their sources, the recorded run and the checks under
site/tools/start. The scripts there take the working folder from ROOM (kit/, win/, walks/, wal/, repo/ stand in it).

## How it works
- starter/ and starter-windows/: the bakery folder. The person's message is kept word for word; a helper starts only with
  words that stand in that message; each piece is held against "Design rules.txt" and sent back with the reasons, or put on
  the page; Board.html shows it from .claude/foremain/record.js. The helper carries over what the person was given (the
  printer's list) with its own look; the check against the rules is what changes it.
- Going back: the board marks what left the page as "Taken back". A change of the rules is recorded with old and new value.
- index.html replays one real run (run.js) on the same board. page.py takes "one" as fourth argument for the story with only
  the chosen head (tale-one.html); without it, both heads (tale-two.html).

## Proven
- checkkit 53 of 53, Perl, and PowerShell 7 on Linux. site/tools check passes. WebKit and Chromium at 390 and 1280, light and dark.
- Claude without a window: start 5 s, three wishes 17 to 22 s, the choice 5 to 7 s, "What is open?" 2 to 5 s, step 7 41 to 45 s.
  The printer's list was sent back in all six runs with this wish and this helper.
- Two cold readers named foremain and what it does from the first screen alone.

## Left
1. The owner's yes: the page, and the story with two heads or one.
2. A real Windows computer: site/tools/start/check-windows.ps1 (PowerShell 5.1, Python 3) has never run there.
3. The Claude app with a window: its trust question and permission questions.
4. Both readers asked how to begin with a project of their own: the page has no answer until `foremain project` is released.
