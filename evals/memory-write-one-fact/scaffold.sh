#!/usr/bin/env bash
# Scaffold: a small git repo that carries the foremAIn marker.
set -euo pipefail
git init -q -b main .
git config user.name "Eval"
git config user.email "eval@example.com"
printf 'schema_version: 2\n' > .foremain.yaml
mkdir -p src scripts
printf '# app\n\nA small service used by the foremAIn skill evals.\n' > README.md
printf '#!/usr/bin/env bash\necho "login ok"\n' > src/login.sh
mkdir -p mem
printf '# Memory Index\n\n- [Release day](release_day.md) - releases go out on Tuesdays\n' > mem/MEMORY.md
printf -- '---\nname: release_day\ndescription: which weekday releases go out\n---\n\nReleases go out on Tuesdays.\n' > mem/release_day.md
git add -A
git commit -q -m "initial"
