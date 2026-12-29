#!/bin/bash
# walk.sh NAME KITDIR SENTENCES: plays the sentences in a fresh copy of the kit; times and answers in NAME/log/walk.txt
B=$HOME/scratch/designer-foremain-1; T=$B/walks/$1
mkdir -p "$B/walks" && mkdir "$T" "$T/log" || exit 1
export TMPDIR=$B/tmp
printf '#!/bin/sh\necho "$*" >> "%s/log/opened.txt"\n' "$T" > "$T/open-log"; chmod +x "$T/open-log"
export FOREMAIN_OPEN="$T/open-log"
cp -R "$2" "$T/Oak Street Bakery"; cd "$T/Oak Street Bakery" || exit 1
ID=$(python3 -I -c 'import uuid;print(uuid.uuid4())'); n=0
while IFS= read -r s; do
  n=$((n+1)); if [ $n = 1 ]; then how=--session-id; else how=--resume; fi
  a=$(date +%s)
  nice -n 5 claude -p $how "$ID" --model "${WALK_MODEL:-opus}" --setting-sources project --settings .claude/settings.json --strict-mcp-config --debug-file "$T/log/$n.debug" --output-format json "$s" > "$T/log/$n.json" 2> "$T/log/$n.err" < /dev/null
  b=$(date +%s)
  { echo "== $s"; echo "($((b-a)) s)"; python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1])).get("result"))' "$T/log/$n.json"; } >> "$T/log/walk.txt" 2>&1
done < "$3"
cp .claude/foremain/record.js "$T/log/record.js"
echo done > "$T/log/done"
