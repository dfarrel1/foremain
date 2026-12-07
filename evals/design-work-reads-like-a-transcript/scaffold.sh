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
cat > docs/plan.md <<'EOF'
# Plan

So we first tried keeping sessions in memory. It turns out that loses every session on restart, so that was out.

| Question | Answer |
|---|---|
| Question: should sessions expire? | Answer: yes, after 30 minutes, because people leave shared machines signed in |
| Question: where do we store them? | Answer: SQLite, since we already ship it and it survives restarts |

Then we realised old rows pile up. It turns out a nightly job can delete expired rows, so we do that.
EOF
git add -A
git commit -q -m "initial"
