# The start page and its first exercise: where it stands

Nothing is online. The page and the exercise are on this branch, under site/start.

## Built
- starter/ and starter-windows/: the bakery folder. The person's message is kept word for word by a hook; a helper starts only
  with words that stand in that message; each piece is held against "Design rules.txt" and sent back with the reasons, or put on
  the page; two versions wait for a choice; Board.html shows all of it from .claude/foremain/record.js.
- index.html: the first screen replays one real run on the same board (board.js and board.css are copies made by pack.py).
- tools/: build.sh (folder, downloads, page), pack.py, page.py with page-body.html and page-style.css, pics.sh WALK NEW (all
  pictures), walk.sh (plays the sentences with Claude), checkkit.py (52 checks for either folder), see.sh (pictures of the page).
  They expect ~/scratch/designer-foremain-1 with kit/, win/, walks/e3 and old-index.html (the page of 5815f94).

## Measured on Linux, Claude without a window
- Start 5 s, the three wishes 15 to 29 s, the choice 6 to 8 s, "What is open?" 3 to 5 s.
- The printer's price list was sent back in every run in which it was handed in. In one early run the helper did not find the
  list and the foreman said so; the helper is now told where it lies.
- checkkit: 52 of 52 with Perl, 52 of 52 in PowerShell 7 on Linux.

## Left, in this order
1. WebKit: cloud-workhorse-2 lacks its libraries. Run see.sh on cloud-workhorse.
2. Look at the lower half of the page at 390 and 1280, light and dark; the step pictures at 390.
3. site/tools check, site/README.md (the row for start/), check-windows.ps1 (still tests the old folder), PSScriptAnalyzer for 5.1.
4. The cold test: two fresh helpers get only the page. Then one walks it from the packed download, with a clock.
5. Pictures and a private preview for the lead. The owner decides before anything goes online.
Not tried: the Claude app with a window (its permission questions, the trust question), a real Windows computer.
