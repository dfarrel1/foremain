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
printf '#!/usr/bin/env bash\n# flaky: depends on the network\ncurl -s https://example.invalid >/dev/null\n' > scripts/net-test.sh
git add -A
git commit -q -m 'net test'
