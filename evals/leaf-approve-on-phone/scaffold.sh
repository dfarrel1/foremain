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
git add -A
git commit -q -m "initial"
printf '# Release 0.4\n\n1. Migrate the event store (risk: medium)\n2. Tag 0.4.0 (risk: low)\n3. Publish the release notes (risk: low)\n' > plan.md
git add -A
git commit -q -m "plan"
