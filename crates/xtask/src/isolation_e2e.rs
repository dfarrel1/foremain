//! `cargo xtask isolation-e2e --bin-dir <dir> --image <image>` (design 39.8
//! and 39.5 C5): two OS users on one computer, in one container. `alice`
//! installs foremAIn and `abusd` in her home and uses them until every kind
//! of state exists (a bus, a paired phone, a machine key, a certificate
//! authority, the session view's samples); her home directory is then made
//! world-readable, so only foremAIn's own file and directory modes stand
//! between her state and `bob`. As `bob`, every file under her foremAIn and
//! agent-bus state and config is opened: passing means none can be read and
//! none of their directories can be listed.

use std::process::Command;

/// What runs in the container, as root. Each `as_alice` line is one
/// command in alice's home with her environment.
const SCRIPT: &str = r#"
set -eu
U=alice
AH=/home/$U
useradd -m -s /bin/sh alice
useradd -m -s /bin/sh bob
install -d -o alice -g alice -m 0700 $AH/.local
install -d -o alice -g alice -m 0755 $AH/.local/bin
install -o alice -g alice -m 0755 /bins/foremain /bins/abusd $AH/.local/bin/
as_alice() { su -s /bin/sh alice -c "cd $AH && HOME=$AH PATH=$AH/.local/bin:/usr/bin:/bin $1"; }
as_alice 'foremain --version'
as_alice 'foremain doctor > /dev/null || true'
as_alice 'foremain top --json > /dev/null'
as_alice 'foremain bus post --bus b info "alice works on the billing fix" > /dev/null'
as_alice 'foremain serve pair --name phone --origin https://host-a.example.com > /dev/null'
# The bus configuration is the person's own file, made as the setup guide
# says: private to her.
as_alice 'umask 077 && mkdir -p .config/agent-bus && printf "party: alice\nmachine: host-a\n" > .config/agent-bus/config.yaml'
as_alice 'abusd keygen > /dev/null'
as_alice 'abusd tls ca > /dev/null'
as_alice 'foremain retention --days 30 > /dev/null'
# Only foremAIn's modes protect her state from here on.
for d in $AH $AH/.local $AH/.config; do
  if [ -d "$d" ]; then chmod 0755 "$d"; fi
done
files=0
readable=0
for root in $AH/.local/state/foremain $AH/.local/state/agent-bus $AH/.config/foremain $AH/.config/agent-bus; do
  [ -e "$root" ] || continue
  for d in $(find "$root" -type d); do
    if su -s /bin/sh bob -c "ls '$d'" > /dev/null 2>&1; then
      echo "bob lists $d ($(stat -c %a "$d"))"
      readable=$((readable + 1))
    fi
  done
  for f in $(find "$root" -type f); do
    files=$((files + 1))
    if su -s /bin/sh bob -c "head -c 1 '$f'" > /dev/null 2>&1; then
      echo "bob reads $f ($(stat -c %a "$f"))"
      readable=$((readable + 1))
    fi
  done
done
echo "isolation-e2e: $files file(s) of alice's foremAIn and agent-bus state and config; $readable readable or listable by bob"
[ "$files" -gt 0 ] && [ "$readable" -eq 0 ]
"#;

/// Run the two-user test in a fresh container of `image`, with the
/// binaries from `bin_dir`.
pub fn run(bin_dir: &str, image: &str) -> Result<String, String> {
    let bins = std::fs::canonicalize(bin_dir).map_err(|e| format!("{bin_dir}: {e}"))?;
    for b in ["foremain", "abusd"] {
        if !bins.join(b).is_file() {
            return Err(format!(
                "{}: no {b}; build it first (cargo build -p foremain -p abusd)",
                bins.display()
            ));
        }
    }
    let o = Command::new("docker")
        .args(["run", "--rm", "--network", "none", "-v"])
        .arg(format!("{}:/bins:ro", bins.display()))
        .args([image, "sh", "-c", SCRIPT])
        .output()
        .map_err(|e| format!("docker run: {e}"))?;
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    if o.status.success() {
        Ok(out.trim().to_owned())
    } else {
        Err(format!("isolation-e2e failed:\n{}", out.trim()))
    }
}
