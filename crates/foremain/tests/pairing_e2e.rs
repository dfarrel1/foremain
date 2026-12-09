//! Pairing two people's computers end to end (design 20.3 and 20.8), on the
//! built binaries: the admin creates the team and invites; the teammate runs
//! `team join` and writes the `abusd.json` team block it prints; the admin
//! runs `team admit`; both computers converge to the signed directory; two
//! real `abusd` daemons then carry posts on the team space both ways over
//! mutual TLS. After `team remove` and convergence, with no restart, the
//! two no longer exchange posts and each keeps its own.
//!
//! `team_join.rs` stops at the directory, and abusd's `team.rs` starts from
//! a directory written by hand; this test joins the two.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BUS: &str = "hc";
const NS: &str = "shared/team-acme";

fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(name))
            .find(|f| f.is_file())
    })
}

fn bin(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_BIN_EXE_foremain")).with_file_name(name);
    if !p.exists() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        assert!(
            Command::new(cargo)
                .args(["build", "-q", "-p", name])
                .status()
                .unwrap()
                .success()
        );
    }
    p
}

/// A port for a daemon to listen on, from 20000 to 29999, outside the
/// kernel's ephemeral range (the range `team_e2e.rs` uses): a port the kernel handed
/// out for `bind(0)` can be handed out again, or taken as the source port of
/// an outgoing connection, before the daemon binds it. The port is written
/// into the team directory at `join`, so the daemon cannot move to another.
/// The start is drawn once per process and each call takes the next
/// number, so two calls never return the same port; the bind proves nothing
/// holds it now.
fn free_port() -> u16 {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};
    static START: OnceLock<u32> = OnceLock::new();
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let start = *START.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        std::process::id().wrapping_mul(7919).wrapping_add(nanos)
    });
    for _ in 0..10_000 {
        let n = start.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed)) % 10_000;
        let port = u16::try_from(20_000 + n).unwrap();
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port from 20000 to 29999");
}

/// One person's computer: HOME, XDG directories, git identity and, for the
/// admin, an SSH signing key. Its daemon is stopped when it drops.
struct Pc {
    root: PathBuf,
    handle: &'static str,
    gitconfig: PathBuf,
    daemon: Option<Child>,
}

impl Pc {
    fn new(base: &Path, handle: &'static str, party: &str, key: Option<&Path>) -> Pc {
        let root = base.join(handle);
        let cfg = root.join("config/agent-bus");
        fs::create_dir_all(&cfg).unwrap();
        fs::write(
            cfg.join("config.yaml"),
            format!("party: {party}\nmachine: {handle}-host\n"),
        )
        .unwrap();
        let gitconfig = root.join("gitconfig");
        let mut g = format!("[user]\n\tname = {handle}\n\temail = {handle}@example.com\n");
        if let Some(k) = key {
            g.push_str(&format!(
                "\tsigningkey = {}\n[gpg]\n\tformat = ssh\n",
                k.display()
            ));
        }
        fs::write(&gitconfig, g).unwrap();
        Pc {
            root,
            handle,
            gitconfig,
            daemon: None,
        }
    }

    /// The person posts to the team space from their own terminal, so
    /// `FOREMAIN_BUS_SHARED=1` is set, as the refusal without it says.
    fn cmd(&self, program: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("FOREMAIN_OWNER", self.handle)
            .env("FOREMAIN_BUS_SHARED", "1")
            .env("GIT_CONFIG_GLOBAL", &self.gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        c
    }

    fn fm(&self, args: &[&str]) -> Output {
        self.cmd(&bin("foremain"), args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.fm(args);
        assert!(
            o.status.success(),
            "{} foremain {args:?}:\n{}{}",
            self.handle,
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn git(&self, dir: &Path, args: &[&str]) {
        let o = self
            .cmd(Path::new("git"), args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    /// The directory convergence applies on this computer.
    fn directory(&self) -> PathBuf {
        self.root
            .join("config/foremain/converged/team/directory.json")
    }

    /// `abusd.json` with the team block `team join` prints, mode 600.
    fn write_abusd_config(&self, team_port: u16) {
        let p = self.root.join("config/agent-bus/abusd.json");
        let v = serde_json::json!({
            "buses": [BUS], "listen": ["tls/127.0.0.1:0"], "poll_ms": 100, "tls": {},
            "team": {
                "name": "acme",
                "directory": self.directory(),
                "buses": [BUS],
                "listen": [format!("tls/127.0.0.1:{team_port}")],
                "reload_ms": 200
            }
        });
        fs::write(&p, serde_json::to_string_pretty(&v).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn start_daemon(&mut self) {
        let log = fs::File::create(self.root.join("abusd.log")).unwrap();
        let child = self
            .cmd(&bin("abusd"), &["run"])
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        self.daemon = Some(child);
    }

    fn log(&self) -> String {
        fs::read_to_string(self.root.join("abusd.log")).unwrap_or_default()
    }

    /// The team space as this person's bus file holds it.
    fn team_space(&self) -> String {
        fs::read_to_string(
            self.root
                .join("state/agent-bus/buses")
                .join(BUS)
                .join(format!("{NS}.jsonl")),
        )
        .unwrap_or_default()
    }

    fn post(&self, msg: &str) {
        self.ok(&["bus", "post", "--bus", BUS, "--ns", NS, "info", msg]);
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        if let Some(mut c) = self.daemon.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn wait_until(
    what: &str,
    limit: Duration,
    mut ok: impl FnMut() -> bool,
    diag: impl Fn() -> String,
) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < limit,
            "waited {}s for {what}\n{}",
            limit.as_secs(),
            diag()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The admin's SSH signing key under `base`, and its `allowed_signers` line.
fn signing_key(base: &Path) -> (PathBuf, String) {
    let key = base.join("admin-key");
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "admin-a", "-f"])
            .arg(&key)
            .status()
            .unwrap()
            .success()
    );
    let public = fs::read_to_string(key.with_extension("pub")).unwrap();
    let mut parts = public.split_whitespace();
    let signers_text = format!(
        "admin-a@example.com {} {}\n",
        parts.next().unwrap(),
        parts.next().unwrap()
    );
    (key, signers_text)
}

/// The team's desired-state repo, as a forge would hold it, and the admin's
/// checkout of it with one signed commit.
fn state_repo(admin: &Pc, base: &Path, signers_text: &str) -> (PathBuf, PathBuf) {
    let remote = base.join("state.git");
    let remote_s = remote.to_str().unwrap();
    admin.git(base, &["init", "-q", "--bare", "-b", "main", remote_s]);
    let state = base.join("admin-state");
    let st = state.to_str().unwrap();
    admin.git(base, &["clone", "-q", remote_s, st]);
    admin.git(&state, &["checkout", "-q", "-b", "main"]);
    fs::write(
        state.join("foremain.state.yaml"),
        "schema_version: 1\nscope: team\n",
    )
    .unwrap();
    fs::write(state.join("allowed_signers"), signers_text).unwrap();
    admin.git(&state, &["add", "-A"]);
    admin.git(&state, &["commit", "-q", "-S", "-m", "state repo"]);
    (remote, state)
}

/// The admin creates team acme with the state repo under `base` and invites
/// the teammate, who joins; the admin admits them; both computers converge
/// to the directory and get `abusd.json` with the team block `join` prints.
/// Returns the admin, the teammate and the admin's state checkout.
fn form_team(base: &Path) -> (Pc, Pc, PathBuf) {
    let (key, signers_text) = signing_key(base);
    let signers = base.join("allowed_signers");
    fs::write(&signers, &signers_text).unwrap();
    let admin = Pc::new(base, "admin-a", "party-a", Some(&key));
    let mate = Pc::new(base, "teammate-b", "party-b", None);
    let (port_a, port_b) = (free_port(), free_port());

    let (remote, state) = state_repo(&admin, base, &signers_text);
    let (remote_s, st) = (remote.to_str().unwrap(), state.to_str().unwrap());

    let endpoint_a = format!("tls/127.0.0.1:{port_a}");
    let endpoint_b = format!("tls/127.0.0.1:{port_b}");
    admin.ok(&[
        "team",
        "create",
        "acme",
        "--state",
        st,
        "--endpoint",
        &endpoint_a,
    ]);
    admin.git(&state, &["push", "-q", "origin", "main"]);
    let invite = base.join("invite.json");
    admin.ok(&[
        "team",
        "invite",
        "teammate-b",
        "--state",
        st,
        "--out",
        invite.to_str().unwrap(),
    ]);

    // The teammate joins and is told the team block for abusd.json.
    let request = base.join("request.json");
    let out = mate.ok(&[
        "team",
        "join",
        invite.to_str().unwrap(),
        "--endpoint",
        &endpoint_b,
        "--out",
        request.to_str().unwrap(),
    ]);
    let block = format!(
        "\"team\": {{\"name\": \"acme\", \"directory\": \"{}\"",
        mate.directory().display()
    );
    assert!(
        out.contains(&block),
        "join names no abusd team block: {out}"
    );
    assert!(out.contains(&endpoint_b), "{out}");

    admin.ok(&["team", "admit", request.to_str().unwrap(), "--state", st]);
    admin.git(&state, &["push", "-q", "origin", "main"]);

    // Both computers follow the state repo and converge to the directory.
    admin.ok(&[
        "converge",
        "init",
        remote_s,
        "--signers",
        signers.to_str().unwrap(),
    ]);
    for pc in [&admin, &mate] {
        pc.ok(&["converge", "--apply"]);
        assert!(
            pc.directory().exists(),
            "{}: no directory applied",
            pc.handle
        );
    }
    admin.write_abusd_config(port_a);
    mate.write_abusd_config(port_b);
    let o = mate.cmd(&bin("abusd"), &["check"]).output().unwrap();
    let check = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(check.contains("members party-a party-b"), "{check}");
    assert!(check.contains("party-a.admin-a-host"), "{check}");
    (admin, mate, state)
}

#[test]
fn a_joined_teammate_and_the_admin_share_the_team_space_until_removal() {
    if which("ssh-keygen").is_none() {
        eprintln!("SKIP: ssh-keygen not on PATH; signed state commits need it");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (mut admin, mut mate, state) = form_team(&base);
    let st = state.to_str().unwrap();

    admin.start_daemon();
    mate.start_daemon();
    let both = |a: &Pc, b: &Pc| format!("admin log:\n{}\nteammate log:\n{}", a.log(), b.log());
    wait_until(
        "each daemon to see the other party",
        Duration::from_secs(30),
        || {
            admin
                .log()
                .contains("peer party-b.teammate-b-host appeared")
                && mate.log().contains("peer party-a.admin-a-host appeared")
        },
        || both(&admin, &mate),
    );

    // Posts cross both ways.
    admin.post("pairing-e2e one, from the admin");
    mate.post("pairing-e2e two, from the teammate");
    wait_until(
        "both posts on both computers",
        Duration::from_secs(30),
        || {
            [&admin, &mate].iter().all(|pc| {
                let t = pc.team_space();
                t.contains("pairing-e2e one") && t.contains("pairing-e2e two")
            })
        },
        || both(&admin, &mate),
    );

    // Removal: the admin's one command; both converge; no restart.
    admin.ok(&["team", "remove", "teammate-b", "--state", st]);
    admin.git(&state, &["push", "-q", "origin", "main"]);
    for pc in [&admin, &mate] {
        pc.ok(&["converge", "--apply"]);
    }
    wait_until(
        "both daemons to apply the removal",
        Duration::from_secs(30),
        || {
            admin.log().contains("removed party-b")
                && mate.log().contains("this party is not a member")
        },
        || both(&admin, &mate),
    );
    // The removed teammate posts first; the admin's later post reaching the
    // teammate's daemon and being dropped there is the sign that enough
    // time has passed for the earlier one to have crossed, had it been let.
    mate.post("pairing-e2e four, from the removed teammate");
    admin.post("pairing-e2e three, from the admin after removal");
    wait_until(
        "the removed teammate's daemon to drop the admin's post",
        Duration::from_secs(30),
        || {
            mate.log()
                .lines()
                .any(|l| l.contains("dropped") && l.contains("unknown signer"))
        },
        || both(&admin, &mate),
    );
    let (a, b) = (admin.team_space(), mate.team_space());
    assert!(
        a.contains("pairing-e2e three"),
        "the admin lost its own post: {a}"
    );
    assert!(
        !a.contains("pairing-e2e four"),
        "a removed party's post reached the admin: {a}"
    );
    assert!(
        !b.contains("pairing-e2e three"),
        "a post reached the removed party: {b}"
    );
    for pc in [&mut admin, &mut mate] {
        assert!(
            pc.daemon.as_mut().unwrap().try_wait().unwrap().is_none(),
            "{}: abusd exited\n{}",
            pc.handle,
            pc.log()
        );
    }
}
