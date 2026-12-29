#!/bin/bash
# see.sh N: the page at the four sizes, first screen and whole, played to the choice and after it
cd "${ROOM:?the working folder}"; export TMPDIR=$PWD/tmp PW=$HOME/scratch/best-04-speed/node_modules/playwright
mkdir -p shots/see$1; node see.js shots/see$1 "file://$PWD/repo/site/start/index.html" 2>&1 | tail -12
cd shots/see$1; montage w-first.png w-choose.png w-picked.png -tile 3x -geometry 800x+6+6 -gravity north a.jpg
convert p-whole.png -crop 390x2600 +repage p-%d.png; montage p-first.png p-choose.png p-picked.png -tile 3x -geometry 390x+6+6 b.jpg; convert w-whole.png -resize 700x w.png
convert w.png -crop 700x2000 +repage w-%d.png; montage w-[0-9].png -tile 3x -geometry +6+6 -gravity north c.jpg; montage p-[0-9].png -tile 4x -geometry 300x+6+6 -gravity north d.jpg
