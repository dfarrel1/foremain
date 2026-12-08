//! `cargo xtask service-e2e --bin-dir <dir> --image <image>` (refactor
//! plan T4): the four user units foremAIn generates (`bus service`,
//! `sessions keeper`, `serve service`, `peripheral resources service`),
//! installed by a fresh user under a real systemd and its user manager, in
//! a container built from `<image>` (a Debian or Ubuntu image; systemd is
//! added). The user writes the configuration the setup guide asks for and
//! pairs a phone first, as `docs/setup/optional.md` orders it. Passing
//! means every unit is active, each does its job (abusd reports ready,
//! serve gives the app shell and refuses `/api/state` to an unpaired
//! caller, peripheral state is written, a bus post lands in the bus file),
//! and each stops through systemd with `Result=success`.
//! The container needs `--privileged` and the host's cgroup tree, so this
//! runs on a disposable machine, not in the pull-request CI.

use std::process::Command;

/// What runs in the container, as root, once systemd is up.
const SCRIPT: &str = r#"
set -u
U=alice
useradd -m -s /bin/sh $U
UID_A=$(id -u $U)
install -d -o $U -g $U -m 0755 /home/$U/.local/bin
install -o $U -g $U -m 0755 /bins/foremain /bins/abusd /home/$U/.local/bin/
chown -R $U:$U /home/$U/.local
loginctl enable-linger $U
i=0; until [ -S /run/user/$UID_A/bus ] || [ $i -ge 100 ]; do sleep 0.2; i=$((i+1)); done
[ -S /run/user/$UID_A/bus ] || { echo "FAIL: no user manager for $U"; exit 1; }
as() { runuser -u $U -- env HOME=/home/$U XDG_RUNTIME_DIR=/run/user/$UID_A DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$UID_A/bus PATH=/home/$U/.local/bin:/usr/bin:/bin sh -c "cd /home/$U && $1"; }
fail=0
check() { if eval "$2"; then echo "ok: $1"; else echo "FAIL: $1"; fail=1; fi; }

# Configuration a person writes by hand: the bus identity, a bus, the phone origin.
as 'umask 077; mkdir -p .config/agent-bus .config/foremain repo'
as 'umask 077; printf "party: p1\nmachine: box\n" > .config/agent-bus/config.yaml'
as 'umask 077; printf "{\"buses\": [\"b\"], \"poll_ms\": 200, \"tls\": false}" > .config/agent-bus/abusd.json'
as 'umask 077; printf "sessions:\n  bus: b\nserve:\n  origin: https://box.example.com\n  listen: 127.0.0.1:8737\n" > .config/foremain/config.yaml'
as 'umask 077; printf "{\"keys\": %s}" "$(abusd keygen)" > .config/agent-bus/trust.json'
as 'abusd check' || echo "note: abusd check fails before install"

# The setup guide's order (docs/setup/optional.md): pair a phone before the serve unit.
as 'foremain serve pair --name phone > /dev/null' || { echo "FAIL: serve pair"; fail=1; }

echo "step: install"
as 'foremain bus service install --apply' > /tmp/i-abusd 2>&1 || { echo "install abusd failed"; cat /tmp/i-abusd; fail=1; }
as 'foremain sessions keeper install --apply' > /tmp/i-keeper 2>&1 || { echo "install keeper failed"; cat /tmp/i-keeper; fail=1; }
as 'foremain serve service install --apply' > /tmp/i-serve 2>&1 || { echo "install serve failed"; cat /tmp/i-serve; fail=1; }
as 'foremain peripheral resources service install --apply' > /tmp/i-res 2>&1 || { echo "install resources failed"; cat /tmp/i-res; fail=1; }
as 'systemctl --user list-unit-files --no-legend' | grep -iE 'abus|foremain' | tee /tmp/units
units=$(awk '{print $1}' /tmp/units | tr '\n' ' ')
check "four units installed ($units)" '[ $(wc -l < /tmp/units) -eq 4 ]'
sleep 5
for u in $units; do
  check "$u active" "as 'systemctl --user is-active --quiet $u'"
done

echo "step: each does its job"
check "abusd ready (journal or log)" "as 'journalctl --user -q --no-pager -u \"*abus*\" 2>/dev/null; cat .local/state/foremain/abusd.log 2>/dev/null' | grep -q 'abusd: ready'"
check "serve gives the app shell on 127.0.0.1:8737 (200)" "[ \"\$(as 'curl -s -o /dev/null -w %{http_code} http://127.0.0.1:8737/')\" = 200 ]"
check "serve refuses /api/state without a paired device (401)" "[ \"\$(as 'curl -s -o /dev/null -w %{http_code} http://127.0.0.1:8737/api/state')\" = 401 ]"
check "peripheral state written (the keeper or the resource watch)" "[ -d /home/$U/.local/state/foremain/peripheral ]"
as 'foremain bus post --bus b info "unit-check" > /dev/null'
check "a bus post lands in the bus file" "grep -rq unit-check /home/$U/.local/state/agent-bus/buses/b/"

echo "step: stop through systemd"
for u in $units; do
  as "systemctl --user stop $u"
  st=$(as "systemctl --user show $u -p Result -p ExecMainCode -p ExecMainStatus -p ActiveState" | tr '\n' ' ')
  echo "stopped $u: $st"
  check "$u inactive after stop, Result=success" "echo '$st' | grep -q 'ActiveState=inactive' && echo '$st' | grep -q 'Result=success'"
done
echo "step: unit files"
for f in /home/$U/.config/systemd/user/*.service; do echo "--- $f"; cat "$f"; done
exit $fail
"#;

const DOCKERFILE: &str = "RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq systemd systemd-sysv dbus-user-session curl >/dev/null && rm -rf /var/lib/apt/lists/*\nCMD [\"/sbin/init\"]\n";

fn docker(args: &[&str]) -> Result<String, String> {
    let o = Command::new("docker")
        .args(args)
        .output()
        .map_err(|e| format!("docker: {e}"))?;
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    if o.status.success() {
        Ok(out)
    } else {
        Err(format!(
            "docker {}: {}",
            args.first().unwrap_or(&""),
            out.trim()
        ))
    }
}

/// Build the systemd image from `image`, start it, run the script, remove it.
pub fn run(bin_dir: &str, image: &str) -> Result<String, String> {
    let bins = std::fs::canonicalize(bin_dir).map_err(|e| format!("{bin_dir}: {e}"))?;
    for b in ["foremain", "abusd"] {
        if !bins.join(b).is_file() {
            return Err(format!(
                "{}: no {b}; build it first (cargo build --release -p foremain -p abusd)",
                bins.display()
            ));
        }
    }
    let ctx = tempfile::tempdir().map_err(|e| e.to_string())?;
    std::fs::write(
        ctx.path().join("Dockerfile"),
        format!("FROM {image}\n{DOCKERFILE}"),
    )
    .map_err(|e| e.to_string())?;
    let tag = "foremain-service-e2e";
    docker(&["build", "-q", "-t", tag, &ctx.path().display().to_string()])?;
    let name = format!("foremain-service-e2e-{}", std::process::id());
    let mount = format!("{}:/bins:ro", bins.display());
    docker(&[
        "run",
        "-d",
        "--name",
        &name,
        "--privileged",
        "--cgroupns=host",
        "-v",
        "/sys/fs/cgroup:/sys/fs/cgroup:rw",
        "--tmpfs",
        "/run",
        "--tmpfs",
        "/run/lock",
        "-v",
        &mount,
        tag,
    ])?;
    let result = exercise(&name);
    let _ = docker(&["rm", "-f", &name]);
    match result {
        Ok(out) => Ok(out.trim().to_owned()),
        Err(e) => Err(format!("service-e2e failed:\n{e}")),
    }
}

/// Wait for systemd in the container, then run the script.
fn exercise(name: &str) -> Result<String, String> {
    let up = (0..60).any(|_| {
        let s = docker(&["exec", name, "systemctl", "is-system-running"]).unwrap_or_else(|e| e);
        if s.contains("running") || s.contains("degraded") {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        false
    });
    if !up {
        return Err("systemd did not come up in the container within 60 s".to_owned());
    }
    docker(&["exec", name, "sh", "-c", SCRIPT])
}
