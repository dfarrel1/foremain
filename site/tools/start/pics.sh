#!/bin/bash
# pics.sh WALK: every picture of the start page, from one recorded run
cd "${ROOM:?the working folder}"; export TMPDIR=$PWD/tmp PW=$HOME/scratch/best-04-speed/node_modules/playwright
W="walks/$1/Oak Street Bakery"; P=repo/site/start/pics; O=shots/pics-$1-$2; mkdir -p $O $P/run
cp kit/.claude/foremain/board.js kit/.claude/foremain/board.css "$W/.claude/foremain/"; cp kit/Board.html "$W/"
cp -R "$W" "$O/right"; (cd "$O/right" && CLAUDE_PROJECT_DIR=$PWD perl .claude/foremain/foremain.pl pick top B)
for f in prices-1:560,350 prices-2:560,350 top-A-1:900,563 top-B-3:900,563; do z=${f#*:}; f=${f%%:*}; node shoot.js $O/$f "file://$PWD/$W/Website/seen-$f.html" $z; cwebp -quiet -q 82 -resize 720 0 $O/$f-${z%,*}-light.png -o $P/run/seen-$f.webp; done
node shoot.js $O/page-A "file://$PWD/$W/Website/index.html" 1100,1100; node shoot.js $O/page-B "file://$PWD/$O/right/Website/index.html" 1100,1100
for s in A B; do cwebp -quiet -q 82 -resize 720 0 $O/page-$s-1100-light.png -o $P/run/page-$s.webp; done
R="walks/$1/log/record.js"; at() { grep -n "$1" "$R" | tail -1 | cut -d: -f1; }
first() { grep -n "$1" "$R" | head -1 | cut -d: -f1; }
mkdir -p $O/s; for s in ready:3:640 work:$(first '"name":"prices"'):760 choose:$(at '"kind":"end"'):620 done:$(wc -l < "$R"):900; do
  IFS=: read name line high <<< "$s"; cp -R "$W" "$O/s/$name"; head -n $line "$R" > "$O/s/$name/.claude/foremain/record.js"
  n=$(grep -c . /dev/null); v=$(grep -c '"page"' "$O/s/$name/.claude/foremain/record.js")
  (cd "$O/s/$name" && cp -R .claude/foremain/versions/$v/*.html /dev/null 2>/dev/null; mkdir v; mv .claude/foremain/pieces v/; mkdir .claude/foremain/pieces; cp .claude/foremain/versions/$v/*.html .claude/foremain/pieces/; cp .claude/foremain/record.js v/; sed -i 's/{"tool_input":.*//' v/record.js; echo '{"tool_input":{"file_path":"Design rules.txt"}}' | CLAUDE_PROJECT_DIR=$PWD perl .claude/foremain/foremain.pl handed; cp v/record.js .claude/foremain/record.js)
  for c in light dark; do node shoot.js $O/$name "file://$PWD/$O/s/$name/Board.html" 1100,$high,$c; e=; [ $c = dark ] && e=-dark; cwebp -quiet -q 80 $O/$name-1100-$c.png -o $P/board-$name$e.webp; done
done
cwebp -quiet -q 82 -resize 800 0 wal/c-boy.jpg -o $P/tale-1.webp; cwebp -quiet -q 82 -resize 800 0 wal/loaf-boy.jpg -o $P/tale-2.webp; cwebp -quiet -q 82 -resize 800 0 wal/brow-boy.jpg -o $P/tale-3.webp
ls $P $P/run | tr '\n' ' '
montage $O/ready-1100-light.png $O/work-1100-light.png $O/choose-1100-light.png $O/done-1100-dark.png -tile 2x -geometry 700x+6+6 $O/sheet.jpg
