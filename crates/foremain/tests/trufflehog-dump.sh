#!/usr/bin/env bash
# Fetch trufflehog (AGPL-3.0) at a pinned commit into DIR, record what its
# detectors report while their own pattern tests run, and write the record
# to OUT (one JSON object per input). The data is fetched here, used under
# trufflehog's own licence, and never committed or redistributed with
# foremAIn. Design 39.6; the test that reads OUT is
# `the_trufflehog_held_out_half_is_measured` in redaction_independent.rs.
#
#   bash crates/foremain/tests/trufflehog-dump.sh DIR OUT
#   FOREMAIN_TRUFFLEHOG_DUMP=OUT cargo test -p foremain --test redaction_independent trufflehog -- --ignored --nocapture
#
# Needs git and Go.
set -eu
COMMIT=f0e85943d890fd2dd7752fa050cad4749bf4a954
dir=$1
out=$2
if [ ! -d "$dir/.git" ]; then
  git clone -q https://github.com/trufflesecurity/trufflehog "$dir"
fi
git -C "$dir" fetch -q origin "$COMMIT"
git -C "$dir" checkout -q --force "$COMMIT"
core="$dir/pkg/engine/ahocorasick/ahocorasickcore.go"
# The search keeps its body under a new name; a wrapper records each input
# with the Raw and RawV2 of every result its matched detectors report.
sed 's/^func (ac \*Core) FindDetectorMatches(chunkData/func (ac *Core) findDetectorMatchesInner(chunkData/' "$core" > "$core.new"
mv "$core.new" "$core"
cat > "$dir/pkg/engine/ahocorasick/zz_record.go" <<'GO'
package ahocorasick

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"sync"
)

var recordMu sync.Mutex

func (ac *Core) FindDetectorMatches(chunkData []byte) []*DetectorMatch {
	ms := ac.findDetectorMatchesInner(chunkData)
	p := os.Getenv("TH_DUMP")
	if p == "" || len(chunkData) > 4000 {
		return ms
	}
	for _, m := range ms {
		res, err := m.Detector.FromData(context.Background(), false, chunkData)
		if err != nil || len(res) == 0 {
			continue
		}
		var raws []string
		for _, r := range res {
			raws = append(raws, string(r.Raw))
			if len(r.RawV2) > 0 {
				raws = append(raws, "V2:"+string(r.RawV2))
			}
		}
		line, _ := json.Marshal(map[string]any{"detector": fmt.Sprintf("%T", m.Detector), "input": string(chunkData), "raws": raws})
		recordMu.Lock()
		f, _ := os.OpenFile(p, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
		f.Write(append(line, '\n'))
		f.Close()
		recordMu.Unlock()
	}
	return ms
}
GO
rm -f "$out"
(cd "$dir" && TH_DUMP="$out" go test -count=1 -p 4 -run _Pattern ./pkg/detectors/... > /dev/null 2>&1) || true
wc -l < "$out"
