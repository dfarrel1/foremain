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
cat > docs/status.md <<'EOF'
Great question! I carefully reviewed everything and I'm happy to share an update.

It's worth noting that, to be honest, the login script now retries up to 3 attempts, which is a big win for robustness going forward.

The release is still on track for Thursday. tests/login_test.sh fails on the timeout case; I'm looking into it.

Hope this helps! Let me know if you want me to dig deeper into anything.
EOF
git add -A
git commit -q -m "initial"
