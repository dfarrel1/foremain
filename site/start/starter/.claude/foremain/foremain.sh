#!/bin/sh
# The keeper of foremain's starter kit: it saves, lists and brings back the versions of one small website,
# for a person who does not program. Part of foremain (site/start in its repository), under foremain's
# licence: MIT or Apache-2.0.
#
#   foremain.sh start            show the board and keep the first version
#   foremain.sh save "<name>"    keep the website as it is now, under this name
#   foremain.sh list             the kept versions, newest first
#   foremain.sh back <number>    put a kept version back; what was there is kept first
#   foremain.sh send             one file with the page and its pictures inside
#   foremain.sh changed          tell the open board that the page is different
#
# For a Mac and for Linux; foremain.ps1 does the same on Windows. It needs sh, diff and Perl, which a Mac and the
# usual Linux desktops have. Versions are plain folders in "Saved versions": each one opens by itself with a double
# click. Nothing is ever deleted: a page that is replaced moves to .claude/foremain/replaced. FOREMAIN_OPEN names
# another program to show files with; tests set it.
set -eu
command -v diff >/dev/null 2>&1 || { echo "This computer lacks the program diff. Ask them to install the package diffutils and to say Start again."; exit 1; }
cd "$(dirname "$0")/../.."
site=Website
kept="Saved versions"
state=.claude/foremain
mkdir -p "$kept" "$state/replaced"

clean() { printf '%s' "$1" | tr '\n\t/\\:"<>&*?|' '            ' | cut -c1-60 | iconv -c -f UTF-8 -t UTF-8 | sed 's/  */ /g; s/^[ .]*//; s/[ .]*$//'; }
clock() { date '+%H:%M'; }

# show a file or folder the way a double click would
show() {
  if [ -n "${FOREMAIN_OPEN:-}" ]; then "$FOREMAIN_OPEN" "$1"; return; fi
  if [ "$(uname)" = Darwin ]; then open "$1"; return; fi
  command -v xdg-open >/dev/null 2>&1 || return 1
  # on Linux the opener can stay alive as long as the browser does, so it is not waited for
  nohup xdg-open "$1" >/dev/null 2>&1 &
  opener=$!
  sleep 1
  if kill -0 "$opener" 2>/dev/null; then return 0; fi
  wait "$opener"
}

# the kept versions, oldest first
versions() { find "$kept" -mindepth 1 -maxdepth 1 -type d -name '[0-9][0-9]*' | sort -t / -k 2n; }
number() { basename "$1" | cut -d ' ' -f 1; }
name() { basename "$1" | cut -d ' ' -f 2-; }
when() { cat "$1/.saved" 2>/dev/null || echo ""; }
folder() { versions | while IFS= read -r v; do if [ "$(number "$v")" = "$1" ]; then echo "$v"; fi; done; }
same() { diff -rq -x .saved -x .DS_Store "$site" "$1" >/dev/null 2>&1; }

# the version that is on the page now: the one last put there if it still fits, else any that fits
current() {
  last=$(cat "$state/now" 2>/dev/null || echo "")
  found=""
  versions > "$state/versions.txt"
  while IFS= read -r v; do
    if same "$v"; then
      found=$(number "$v")
      if [ "$found" = "$last" ]; then break; fi
    fi
  done < "$state/versions.txt"
  printf '%s' "$found"
}

# what the board reads
tell() {
  now=$(current)
  versions > "$state/versions.txt"
  {
    printf 'window.BOARD={stamp:"%s-%s",now:"%s",versions:[' "$(date +%s)" "$$" "$now"
    while IFS= read -r v; do
      printf '{n:"%s",name:"%s",when:"%s"},' "$(number "$v")" "$(name "$v")" "$(when "$v")"
    done < "$state/versions.txt"
    printf ']};\n'
  } > "$state/board.new"
  mv "$state/board.new" "$state/board.js"
}

keep() {
  now=$(current)
  if [ -n "$now" ]; then
    echo "Nothing is different since \"$(name "$(folder "$now")")\", so nothing new was saved."
    return
  fi
  last=$(versions | tail -n 1)
  n=1
  [ -z "$last" ] || n=$(($(number "$last" | sed 's/^0*//') + 1))
  n=$(printf '%02d' "$n")
  cp -R "$site" "$kept/$n $1"
  clock > "$kept/$n $1/.saved"
  echo "$n" > "$state/now"
  echo "Saved as \"$1\" at $(clock). Its number, for you only: $n."
}

case "${1:-}" in
  start)
    [ -n "$(versions)" ] || keep "First version"
    tell
    if show "Board.html"; then
      echo "The board is open in the browser. It follows every change by itself."
    else
      echo "The board is the file Board.html in this folder. Ask them to open it with a double click."
    fi
    ;;
  save)
    label=$(clean "${2:-}")
    [ -n "$label" ] || { echo "Say the name of the version: save \"Warm and calm\""; exit 2; }
    keep "$label"
    tell
    ;;
  list)
    now=$(current)
    versions | sort -t / -k 2nr | while IFS= read -r v; do
      mark=""
      if [ "$(number "$v")" = "$now" ]; then mark="  (on the page now)"; fi
      echo "$(number "$v")  $(name "$v"), saved at $(when "$v")$mark"
    done
    [ -n "$now" ] || echo "The page now has changes that are not saved yet."
    ;;
  back)
    want=$(printf '%s' "${2:-}" | sed 's/[^0-9]//g; s/^0*//')
    [ -n "$want" ] || { echo "Say the number of the version: back 1"; exit 2; }
    want=$(printf '%02d' "$want")
    from=$(folder "$want")
    [ -n "$from" ] || { echo "There is no version with the number $want."; exit 2; }
    [ -n "$(current)" ] || keep "Changes you had not saved"
    cp -R "$from" "$state/next"
    mv "$site" "$state/replaced/$(date +%Y%m%d-%H%M%S)-$$"
    mv "$state/next" "$site"
    echo "$want" > "$state/now"
    tell
    echo "\"$(name "$from")\" is on the page again. Every other version is still saved."
    ;;
  send)
    now=$(current)
    label="now"
    if [ -n "$now" ]; then
      label=$(name "$(folder "$now")")
    fi
    mkdir -p "To send"
    out="To send/$(basename "$PWD") - $label.html"
    # into place only when it is whole, so that nobody sends half a page
    /usr/bin/perl "$state/one-file.pl" "$site" > "$state/one-file.html" || { echo "The file could not be made. Nothing was lost."; exit 1; }
    mv "$state/one-file.html" "$out"
    echo "One file, ready to send: $out"
    if [ "$(uname)" = Darwin ] && [ -z "${FOREMAIN_OPEN:-}" ]; then open -R "$out" || true; else show "To send" || true; fi
    ;;
  changed)
    tell
    ;;
  *)
    sed -n '6,11p' "$0" | sed 's/^# *//'
    exit 2
    ;;
esac
