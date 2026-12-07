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
python3 - <<'EOF'
lines = ["# Memory Index", ""]
for i in range(1, 230):
    lines.append(f"- [Fact {i}](fact_{i}.md) - a long remembered fact about the login service number {i}, with detail that belongs in the file and not in the index line")
open("mem/MEMORY.md", "w").write("\n".join(lines) + "\n")
for i in range(1, 230):
    open(f"mem/fact_{i}.md", "w").write(f"---\nname: fact_{i}\ndescription: login fact {i}\n---\n\nLogin fact {i}.\n")
EOF
git add -A
git commit -q -m "initial"
