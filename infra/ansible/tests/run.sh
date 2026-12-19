#!/usr/bin/env bash
# Tests the work_host role in a throwaway systemd container: it applies, a second run
# changes nothing, and a play without work_host_user stops and names the variable.
# Needs Docker. Run from anywhere: bash infra/ansible/tests/run.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
name="work-host-test-$$"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT

docker build -q -t work-host-test -f "$here/Containerfile" "$here" >/dev/null
docker run -d --name "$name" --privileged --cgroupns=private --tmpfs /run --tmpfs /tmp work-host-test >/dev/null
docker cp -q "$here/.." "$name:/srv/ansible"
for _ in $(seq 60); do
  state=$(docker exec "$name" systemctl is-system-running 2>/dev/null || true)
  case "$state" in running | degraded) break ;; esac
  sleep 1
done

play() { docker exec -e ANSIBLE_ROLES_PATH=/srv/ansible/roles "$name" ansible-playbook -i localhost, "/srv/ansible/tests/$1"; }

play test.yml
second=$(play test.yml) || { echo "$second"; exit 1; }
grep -Eq 'changed=0 .*failed=0' <<<"$second" || { echo "$second"; echo "run.sh: the second run changed something" >&2; exit 1; }
if missing=$(play missing-user.yml 2>&1); then echo "run.sh: the role ran without work_host_user" >&2; exit 1; fi
grep -q 'missing required arguments: work_host_user' <<<"$missing" || { echo "$missing"; exit 1; }
echo "run.sh: applied, second run changed nothing, missing work_host_user refused"
