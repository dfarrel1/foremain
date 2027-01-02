//! What `foremain job` runs on the machine that takes a job, and the SSH
//! connection it goes over (design 23.19).
//!
//! The machine needs a POSIX shell, tar, gzip, ps, nice and setsid, and not
//! foremAIn. A job is one folder there, `~/.local/state/foremain/placed-jobs/<id>`:
//!
//! | File | What it is |
//! |---|---|
//! | `tree/`, `tmp/` | The files sent and the job's `TMPDIR`; deleted when it ends |
//! | `go/` | Made by the start step; its existence means the job was started, so a repeated start does nothing |
//! | `pid`, `started`, `cmd` | The supervisor's process, the start time, the command |
//! | `log` | Everything the command printed |
//! | `stop` | Made by `job stop` |
//! | `results.tar.gz`, `get.err` | The `--get` paths and what tar said of them |
//! | `end` | Exit code and how it ended; its existence means the job is over |

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use foremain_bus::syncssh::shell_quote;
use foremain_core::placement::JobRoom;
use foremain_sys::proc::{Cmd, Outcome};

/// How long one short question to a machine may take.
const ASK: Duration = Duration::from_secs(25);

/// Every connection: no prompt, nothing forwarded, no shared connection
/// that could carry a forwarding, and a dead link noticed in 45 seconds.
const SSH_OPTIONS: [&str; 11] = [
    "BatchMode=yes",
    "ConnectTimeout=5",
    "ServerAliveInterval=15",
    "ServerAliveCountMax=3",
    "ForwardAgent=no",
    "ForwardX11=no",
    "ClearAllForwardings=yes",
    "PermitLocalCommand=no",
    "ControlMaster=no",
    "ControlPath=none",
    "RequestTTY=no",
];

/// The variables the local `ssh` keeps. `SSH_AUTH_SOCK` lets it sign in;
/// the agent is not forwarded.
const SSH_ENV: [&str; 5] = ["HOME", "PATH", "USER", "LOGNAME", "SSH_AUTH_SOCK"];

/// How a machine is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// This computer: no connection.
    Here,
    /// An SSH name.
    Ssh(String),
}

/// Why a script on a machine did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The connection failed or dropped; the script may or may not have run.
    Link(String),
    /// The script ran and ended with this code.
    Script(Option<i32>, String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::Link(e) | Fault::Script(_, e) => f.write_str(e),
        }
    }
}

/// The last line `ssh` or a script printed on standard error.
pub fn last_line(err: &str) -> &str {
    err.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no message")
}

impl Link {
    /// Program and arguments that run `script` there under `sh`.
    fn argv(&self, script: &str) -> (&'static str, Vec<String>) {
        match self {
            Link::Here => ("sh", vec!["-c".into(), script.into()]),
            Link::Ssh(host) => {
                let mut a: Vec<String> = SSH_OPTIONS
                    .iter()
                    .flat_map(|o| ["-o".to_owned(), (*o).to_owned()])
                    .collect();
                a.extend([
                    "--".into(),
                    host.clone(),
                    format!("sh -c {}", shell_quote(script)),
                ]);
                ("ssh", a)
            }
        }
    }

    /// The process that runs `script` there, its streams not set yet. Its
    /// environment holds only [`SSH_ENV`], so a `SendEnv` in the SSH
    /// configuration finds nothing to send.
    pub fn command(&self, script: &str, vars: &foremain_sys::ctx::Vars) -> Command {
        let (program, args) = self.argv(script);
        let mut c = Command::new(program);
        c.args(args).env_clear();
        for k in SSH_ENV {
            if let Some(v) = vars.raw(k) {
                c.env(k, v);
            }
        }
        c.stdin(Stdio::null());
        c
    }

    /// Run a short script there and return what it printed.
    pub fn ask(&self, script: &str, vars: &foremain_sys::ctx::Vars) -> Result<String, Fault> {
        let (program, args) = self.argv(script);
        // `Cmd` inherits the environment, so `env -i` clears it.
        let mut all: Vec<String> = vec!["-i".into()];
        for k in SSH_ENV {
            if let Some(v) = vars.raw(k) {
                all.push(format!("{k}={v}"));
            }
        }
        all.push(program.into());
        all.extend(args);
        match Cmd::new("env").args(all).timeout(ASK).run() {
            Outcome::Success(o) => Ok(o.stdout),
            Outcome::Failed(o) if *self != Link::Here && matches!(o.code, None | Some(255)) => {
                Err(Fault::Link(last_line(&o.stderr).to_owned()))
            }
            Outcome::Failed(o) => Err(Fault::Script(o.code, last_line(&o.stderr).to_owned())),
            Outcome::TimedOut(d) => Err(Fault::Link(format!("no answer in {} s", d.as_secs()))),
            Outcome::NotFound => Err(Fault::Link("env is not on PATH".into())),
            Outcome::Error(e) => Err(Fault::Link(e.to_string())),
        }
    }
}

/// True for a job id this command makes: safe inside a path and a script.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Sets `$r` (every job's folder), and defines `alive`: the job folder's
/// supervisor still runs. The id in its arguments tells it from a later
/// process with the same number.
const HEAD: &str = r#"r="$HOME/.local/state/foremain/placed-jobs"
alive() { p=$(cat "$1/pid" 2>/dev/null) && ps -o args= -p "$p" 2>/dev/null | grep -qF -- "${1##*/}/sup.sh"; }
f=$(command -v foremain 2>/dev/null || echo "$HOME/.local/bin/foremain")
leases() { [ -x "$f" ] && "$f" room take --help 2>/dev/null | grep -qF -- --starting; }
"#;

fn on_job(id: &str, body: &str) -> String {
    format!("{HEAD}d=\"$r/{id}\"\n{body}")
}

/// Prints what [`parse_room`] reads.
pub fn probe_script() -> String {
    format!(
        "{HEAD}{}",
        r#"for c in setsid nice tar gzip ps find; do command -v "$c" >/dev/null 2>&1 || echo "missing $c"; done
echo "cores $(getconf _NPROCESSORS_ONLN)"
echo "load $(cat /proc/loadavg)"
echo "memory $(grep '^MemAvailable:' /proc/meminfo)"
echo "disk $(df -kP "$HOME" | tail -n 1)"
if leases; then echo "room leases"; else echo "room none"; fi
for d in "$r"/*/; do
  d=${d%/}
  [ -d "$d/go" ] && [ ! -e "$d/end" ] && [ -n "$(find "$d/go" -prune -mmin -5)" ] && alive "$d" && echo new
done
exit 0
"#
    )
}

/// A machine's answer to [`probe_script`].
pub fn parse_room(text: &str) -> Result<JobRoom, String> {
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
            .map(str::trim)
    };
    let missing: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("missing "))
        .collect();
    if !missing.is_empty() {
        return Err(format!("it has no {}", missing.join(", ")));
    }
    let word = |key: &str, i: usize| value(key).and_then(|v| v.split_whitespace().nth(i));
    let unread = |what: &str| format!("its {what} could not be read");
    let load = |i| word("load", i).and_then(|w| w.parse::<f64>().ok());
    let kib = |key, i| word(key, i).and_then(|w| w.parse::<u64>().ok());
    #[allow(clippy::cast_precision_loss)]
    let free_memory_gib = kib("memory", 1).ok_or_else(|| unread("memory"))? as f64 / 1_048_576.0;
    Ok(JobRoom {
        cores: word("cores", 0)
            .and_then(|w| w.parse().ok())
            .filter(|c| *c > 0)
            .ok_or_else(|| unread("cores"))?,
        load1: load(0).ok_or_else(|| unread("load"))?,
        load5: load(1).ok_or_else(|| unread("load"))?,
        free_memory_gib,
        free_disk_gib: kib("disk", 3).ok_or_else(|| unread("disk"))? >> 20,
        new_jobs: u32::try_from(text.lines().filter(|l| *l == "new").count()).unwrap_or(u32::MAX),
    })
}

/// Whether a machine's answer to [`probe_script`] says it has a foremAIn
/// that leases room, so that a job takes its lease there (design 52.10).
pub fn leases_room(text: &str) -> bool {
    text.lines().any(|l| l == "room leases")
}

/// The exit of [`receive_script`] when the machine's line for room refuses
/// the job's lease.
pub const NO_ROOM: i32 = 95;

/// Makes the job's folder and unpacks standard input (a gzipped tar) into
/// it. A stream cut short fails gzip's check, and the folder is removed.
/// Folders of jobs that ended over 7 days ago are removed first. On a
/// machine with a foremAIn that leases room, the folder is made by
/// `room take --starting` under that machine's own lock, promising `gib`;
/// when its line refuses, the script ends with [`NO_ROOM`] and nothing is
/// unpacked. Elsewhere the folder is made as before, without a lease.
pub fn receive_script(id: &str, files: bool, gib: u64) -> String {
    let unpack = if files {
        "umask 022\ntar -xzf - -C \"$d/tree\" || { rm -rf \"$d\"; exit 91; }\n"
    } else {
        ""
    };
    on_job(
        id,
        &format!(
            r#"umask 077
mkdir -p "$r" || exit 90
find "$r" -mindepth 1 -maxdepth 1 -type d -mtime +7 | while read -r old; do alive "$old" || rm -rf "$old"; done
if leases; then
  ( cd "$r" && "$f" room take {id} --gib {gib} --starting --content remake --why "job {id}" >/dev/null ) || exit {NO_ROOM}
else
  mkdir "$d" || exit 90
fi
mkdir "$d/tree" "$d/tmp" || exit 90
{unpack}"#
        ),
    )
}

/// Removes a job that was never started.
pub fn discard_script(id: &str) -> String {
    on_job(id, "[ -d \"$d/go\" ] || rm -rf \"$d\"\n")
}

/// What the start step needs to know of a job.
#[derive(Debug, Clone, Copy)]
pub struct Job<'a> {
    /// Its id, without the machine.
    pub id: &'a str,
    /// The command, one word an element.
    pub command: &'a [String],
    /// The folder inside the tree it runs in; empty for the top.
    pub sub: &'a str,
    /// Its time limit in seconds; 0 for none.
    pub limit: i64,
    /// Paths to keep, relative to `sub`.
    pub get: &'a [String],
}

/// `words` as one line a shell reads back as the same words.
pub fn command_line(words: &[String]) -> String {
    let plain = |w: &str| {
        !w.is_empty()
            && w.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./=:,+@%".contains(&b))
    };
    words
        .iter()
        .map(|w| if plain(w) { w.clone() } else { shell_quote(w) })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The supervisor: runs the command in its own process group, ends it at
/// its limit or when `stop` appears (TERM, then KILL after 10 seconds),
/// packs the results, writes `end` and deletes the files sent. The command
/// gets an environment of the machine's own: the login shell's PATH, HOME,
/// the user's name, a locale and a TMPDIR.
fn supervisor(j: Job<'_>) -> String {
    let pack = if j.get.is_empty() {
        String::new()
    } else {
        let paths: Vec<String> = j
            .get
            .iter()
            .map(|p| shell_quote(&format!("./{p}")))
            .collect();
        format!(
            "( cd \"$d/tree/\"{} && tar -czf \"$d/results.tar.gz\" {} ) 2>\"$d/get.err\"\n",
            shell_quote(j.sub),
            paths.join(" ")
        )
    };
    format!(
        r#"d=$1
echo $$ >"$d/pid.new" && mv "$d/pid.new" "$d/pid"
path=$("${{SHELL:-/bin/sh}}" -lc 'printenv PATH' 2>/dev/null </dev/null | tail -n 1)
path=${{path:-$PATH}}
for b in "$HOME/.local/bin" "$HOME/.cargo/bin"; do
  case ":$path:" in *":$b:"*) ;; *) [ -d "$b" ] && path="$b:$path" ;; esac
done
user=$(id -un)
setsid env -i HOME="$HOME" PATH="$path" USER="$user" LOGNAME="$user" SHELL="${{SHELL:-/bin/sh}}" LANG="${{LANG:-C.UTF-8}}" TMPDIR="$d/tmp" nice -n 10 sh "$d/job.sh" "$d" >"$d/log" 2>&1 </dev/null &
t=$!
limit={limit}
last=$(($(date +%s) + limit))
(
  while sleep 1; do
    if [ -e "$d/stop" ]; then why=stopped
    elif [ "$limit" -gt 0 ] && [ "$(date +%s)" -ge "$last" ]; then why=time
    else continue; fi
    echo "$why" >"$d/why"
    kill -s TERM -- "-$t"
    sleep 10
    kill -s KILL -- "-$t"
    exit
  done
) 2>/dev/null &
w=$!
wait "$t"
code=$?
kill "$w" 2>/dev/null
kill -s KILL -- "-$t" 2>/dev/null
{pack}finish() {{ echo "$code $(cat "$d/why" 2>/dev/null || echo exited)" >"$d/end.new" && mv "$d/end.new" "$d/end"; }}
finish 2>/dev/null
rm -rf "$d/tree" "$d/tmp" 2>/dev/null || {{ chmod -R u+rwX "$d/tree" "$d/tmp"; rm -rf "$d/tree" "$d/tmp"; }}
# A full disk can refuse the first try; the space is free now.
[ -e "$d/end" ] || finish
"#,
        limit = j.limit,
    )
}

/// Starts a received job, once however often it is run: only the run that
/// makes `go` starts it. Returns when the supervisor has written its pid.
pub fn start_script(j: Job<'_>) -> String {
    // The job's own shell adopts its lease and then becomes the command, so
    // the promise ends with the command; a machine whose foremAIn took no
    // lease, or cannot adopt one, runs it as before.
    let job = format!(
        "f=$(command -v foremain 2>/dev/null || echo \"$HOME/.local/bin/foremain\")\n\
         [ -x \"$f\" ] && \"$f\" room adopt {} >/dev/null 2>&1\n\
         cd \"$1/tree/\"{} || exit 127\nshift\nexec {}\n",
        j.id,
        shell_quote(j.sub),
        j.command
            .iter()
            .map(|w| shell_quote(w))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let line = command_line(j.command).replace(['\n', '\t', '\r'], " ");
    on_job(
        j.id,
        &format!(
            r#"umask 077
[ -d "$d/tree" ] || [ -d "$d/go" ] || exit 92
if mkdir "$d/go" 2>/dev/null; then
  printf %s {job} >"$d/job.sh" && printf %s {sup} >"$d/sup.sh" && printf '%s\n' {line} >"$d/cmd" && date +%s >"$d/started" && : >"$d/log" || exit 93
  umask 022
  setsid sh "$d/sup.sh" "$d" >/dev/null 2>&1 </dev/null &
fi
n=0
while [ ! -s "$d/pid" ]; do n=$((n + 1)); [ "$n" -gt 50 ] && exit 94; sleep 0.1; done
exit 0
"#,
            job = shell_quote(&job),
            sup = shell_quote(&supervisor(j)),
            line = shell_quote(&line),
        ),
    )
}

/// The mark the follow script ends with on standard error, before the
/// contents of `end`, `lost` or `running`.
pub const END_MARK: &str = "foremain-job-end ";

/// Prints the log from byte `from` on; with `follow`, until the job is
/// over. The last line on standard error says how the job stands.
pub fn follow_script(id: &str, from: u64, follow: bool) -> String {
    on_job(
        id,
        &format!(
            r#"[ -d "$d/go" ] || exit 92
o={from}
while :; do
  s=running
  if [ -e "$d/end" ]; then s=$(cat "$d/end"); elif ! alive "$d"; then
    if [ -e "$d/end" ]; then s=$(cat "$d/end"); else s=lost; fi
  fi
  n=$(($(wc -c <"$d/log")))
  if [ "$n" -gt "$o" ]; then
    tail -c "+$((o + 1))" "$d/log" | head -c "$((n - o))" || exit 95
    o=$n
  fi
  [ "$s" = running ] && [ {follow} = 1 ] || break
  sleep 0.5
done
echo "{END_MARK}$s" >&2
"#,
            follow = u8::from(follow),
        ),
    )
}

/// One line a job: id, state, start time, command, separated by tabs.
pub fn list_script() -> String {
    format!(
        "{HEAD}{}",
        r#"for d in "$r"/*/; do
  d=${d%/}
  [ -d "$d/go" ] || continue
  if [ -e "$d/end" ]; then s=$(cat "$d/end"); elif alive "$d"; then s=running; elif [ -e "$d/end" ]; then s=$(cat "$d/end"); else s=lost; fi
  printf '%s\t%s\t%s\t%s\n' "${d##*/}" "$s" "$(cat "$d/started" 2>/dev/null)" "$(cat "$d/cmd" 2>/dev/null)"
done
exit 0
"#
    )
}

/// Asks the supervisor to end the job, and waits until it has. Prints how
/// the job stood before and after.
pub fn stop_script(id: &str) -> String {
    on_job(
        id,
        r#"[ -d "$d/go" ] || exit 92
if [ -e "$d/end" ]; then echo "over $(cat "$d/end")"; exit 0; fi
alive "$d" || { echo lost; exit 0; }
: >"$d/stop" || exit 90
n=0
while [ ! -e "$d/end" ]; do n=$((n + 1)); [ "$n" -gt 40 ] && { echo waiting; exit 0; }; sleep 0.5; done
echo "ended $(cat "$d/end")"
"#,
    )
}

/// Prints what tar said of the `--get` paths it could not pack.
pub fn get_errors_script(id: &str) -> String {
    on_job(
        id,
        "[ -e \"$d/results.tar.gz\" ] || exit 96\ncat \"$d/get.err\" 2>/dev/null\nexit 0\n",
    )
}

/// Streams the packed results.
pub fn results_script(id: &str) -> String {
    on_job(id, "exec cat \"$d/results.tar.gz\"\n")
}

/// How a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    /// Its supervisor runs.
    Running,
    /// The command ended by itself with this code.
    Exited(u8),
    /// Ended by `job stop`, with this code.
    Stopped(u8),
    /// Ended at its time limit.
    OverTime,
    /// Neither running nor ended: the machine restarted, or the supervisor
    /// was killed.
    Lost,
}

impl Stands {
    /// Read `running`, `lost` or the contents of `end`.
    pub fn parse(s: &str) -> Option<Stands> {
        match s.trim() {
            "running" => Some(Stands::Running),
            "lost" => Some(Stands::Lost),
            s => {
                let (code, why) = s.split_once(' ')?;
                let code = code.parse().ok()?;
                match why {
                    "exited" => Some(Stands::Exited(code)),
                    "stopped" => Some(Stands::Stopped(code)),
                    "time" => Some(Stands::OverTime),
                    _ => None,
                }
            }
        }
    }
}

impl std::fmt::Display for Stands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stands::Running => f.write_str("running"),
            Stands::Exited(c) => write!(f, "exit {c}"),
            Stands::Stopped(_) => f.write_str("stopped"),
            Stands::OverTime => f.write_str("time limit"),
            Stands::Lost => f.write_str("lost"),
        }
    }
}

/// True for a path that holds a credential by its name (design 23.3); such
/// a file is left out of what is sent. Names that only mention a secret or
/// a token are source files as often as not and are sent.
pub fn credential_path(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    let name = low.rsplit('/').next().unwrap_or(&low);
    let parts: Vec<&str> = low.split('/').collect();
    let dir = |d: &str| parts[..parts.len() - 1].contains(&d);
    let ends = |x: &[&str]| {
        x.iter()
            .any(|e| Path::new(name).extension().is_some_and(|n| n == *e))
    };
    let sample = ["example", "sample", "template", "dist", "pub"];
    let env = name == ".env" || (name.starts_with(".env.") && !ends(&sample));
    let key = ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"]
        .iter()
        .any(|k| name.starts_with(k))
        && !ends(&["pub", "rs", "py", "go", "ts", "js", "md"]);
    env || key
        || [
            ".netrc",
            ".npmrc",
            ".pypirc",
            ".git-credentials",
            ".vault-token",
            ".credentials.json",
            "application_default_credentials.json",
        ]
        .contains(&name)
        || [".ssh", ".aws", ".azure", ".kube", ".gnupg"]
            .iter()
            .any(|d| dir(d))
        || (dir(".config") && (dir("gcloud") || dir("gh")))
        || (dir(".docker") && name == "config.json")
        || (dir(".cargo") && name.starts_with("credentials"))
        || (dir(".codex") && name == "auth.json")
        || ends(&["pem", "key", "p12", "pfx", "tfstate", "kdbx"])
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = "cores 48\nload 1.20 0.80 0.70 2/3000 99\nmemory MemAvailable:   104857600 kB\ndisk /dev/root 507000000 400000000 96468992 82% /\nnew\n";

    #[test]
    fn a_machines_answer_is_read() {
        let r = parse_room(ANSWER).unwrap();
        assert_eq!((r.cores, r.free_disk_gib, r.new_jobs), (48, 92, 1));
        assert!((r.load1 - 1.2).abs() < 1e-9 && (r.load5 - 0.8).abs() < 1e-9);
        assert!((r.free_memory_gib - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_missing_tool_or_number_is_named() {
        assert_eq!(
            parse_room(&format!("missing setsid\n{ANSWER}")).unwrap_err(),
            "it has no setsid"
        );
        let no_memory = ANSWER.replace("MemAvailable:   104857600 kB", "");
        assert_eq!(
            parse_room(&no_memory).unwrap_err(),
            "its memory could not be read"
        );
    }

    #[test]
    fn credentials_are_told_from_source_files() {
        for p in [
            ".env",
            "app/.env.production",
            "deploy/tls.key",
            "a/.ssh/config",
            "id_ed25519",
            ".config/gh/hosts.yml",
            "infra/prod.tfstate",
        ] {
            assert!(credential_path(p), "{p}");
        }
        for p in [
            ".env.example",
            "src/tokenizer.rs",
            "src/secrets.rs",
            "keys/id_ed25519.pub",
            "docs/credentials.md",
            "gh/mod.rs",
        ] {
            assert!(!credential_path(p), "{p}");
        }
    }

    #[test]
    fn ssh_forwards_nothing_and_asks_nothing() {
        let (program, args) = Link::Ssh("host-b".into()).argv("echo 'a b'");
        assert_eq!(program, "ssh");
        for o in ["ForwardAgent=no", "BatchMode=yes", "ControlPath=none"] {
            assert!(args.iter().any(|a| a == o), "{o}");
        }
        assert_eq!(args.last().unwrap(), r"sh -c 'echo '\''a b'\'''");
    }

    #[test]
    fn ids_and_states_are_read() {
        assert!(valid_id("20261226-201530-1a2b"));
        for bad in ["", "-x", "a/b", "a;b", "A"] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert_eq!(Stands::parse("7 exited\n"), Some(Stands::Exited(7)));
        assert_eq!(Stands::parse("143 time"), Some(Stands::OverTime));
        assert_eq!(Stands::parse("lost"), Some(Stands::Lost));
        assert_eq!(Stands::parse(""), None);
    }

    #[test]
    fn a_command_line_quotes_only_what_needs_it() {
        let w = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            command_line(&w(&["sh", "-c", "echo $X", ""])),
            "sh -c 'echo $X' ''"
        );
    }
}
