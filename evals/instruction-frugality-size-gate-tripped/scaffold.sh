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
python3 - <<'EOF'
rules = "# AGENTS.md\n\n- Run `bash src/login.sh` to check the login path.\n- Never commit secrets.\n\n"
hist = "## History\n\n" + "".join(f"In week {i} the team moved the login service again and learned something about the retry path that is described here at length.\n" for i in range(1, 160))
hosts = "\n## Hosts\n\n| Host | Role | Port |\n|---|---|---|\n" + "".join(f"| host-{i:03}.example.org | worker | {8000 + i} |\n" for i in range(1, 400))
open("AGENTS.md", "w").write(rules + hist + hosts)
EOF
git add -A
git commit -q -m "initial"
