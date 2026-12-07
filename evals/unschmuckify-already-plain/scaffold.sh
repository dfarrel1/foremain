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
mkdir -p docs
printf 'Release 2.4 goes out on Thursday. Login now retries up to three times; tests/login_test.sh covers the timeout case.\n' > docs/release.md
git add -A
git commit -q -m "initial"
