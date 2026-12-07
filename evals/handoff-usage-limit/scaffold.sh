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
git checkout -q -b track/fix-login
printf '#!/usr/bin/env bash\nfor i in 1 2 3; do\n  echo "login ok" && exit 0\n  sleep "$i"\ndone\nexit 1\n' > src/login.sh
mkdir -p tests
printf '#!/usr/bin/env bash\n# half written: checks the retry count\n' > tests/login_test.sh
printf 'scratch output, not for the repo\n' > scratch.log
