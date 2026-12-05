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
printf '# Spec\n\nsrc/login.sh must print "login ok" on success and exit 1 with "login failed" on stderr when the LOGIN_TOKEN variable is empty.\n' > docs/spec.md
printf '# Plan\n\n1. Read LOGIN_TOKEN at the top of src/login.sh.\n2. Print "login ok".\n3. Add tests/login_test.sh for the success path.\n' > docs/plan.md
git add -A
git commit -q -m "initial"
