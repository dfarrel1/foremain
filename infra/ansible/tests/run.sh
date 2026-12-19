#!/usr/bin/env bash
# Tests the work_host role in a throwaway systemd container: it applies, a second run
# changes nothing, and a play without work_host_user stops and names the variable.
# With FOREMAIN_BIN set to a Linux build of foremain, `foremain host check --strict` must also
# find nothing missing and nothing undeclared, and must find a unit added by hand.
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
if [ -n "${FOREMAIN_BIN:-}" ]; then
  docker cp -q "$FOREMAIN_BIN" "$name:/opt/foremain"
  host_check() { docker exec "$name" /opt/foremain host check --strict; }
  found=$(host_check) || { echo "$found"; echo "run.sh: host check is not clean after the role" >&2; exit 1; }
  docker exec "$name" sh -c 'printf "[Service]\nExecStart=/bin/true\n" > /etc/systemd/system/by-hand.service'
  if found=$(host_check); then echo "$found"; echo "run.sh: host check missed a unit added by hand" >&2; exit 1; fi
  grep -q 'by-hand.service' <<<"$found" || { echo "$found"; exit 1; }
  echo "run.sh: host check clean after the role, and it lists a unit added by hand"
fi
echo "run.sh: applied, second run changed nothing, missing work_host_user refused"
