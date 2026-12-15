//! Setting up Claude Code accounts for rotation (design 31.9):
//! `foremain sessions accounts add <name>` makes an account directory and
//! runs its one interactive sign-in; `foremain sessions accounts keychain`
//! lists Claude Code's items in the macOS login keychain by name only, the
//! measurement that decides whether sign-ins are per directory or shared.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::ctx::Ctx;

/// The prefix of Claude Code's keychain items.
pub const SERVICE_PREFIX: &str = "Claude Code-credentials";

/// One generic-password item: its service and account names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Item {
    /// The service name (`Claude Code-credentials`, or a suffixed one).
    pub service: String,
    /// The account name.
    pub account: String,
}

/// Claude Code's items in `security dump-keychain` output (attributes
/// only; that output carries no secret without `-d`).
pub fn parse_dump(text: &str) -> Vec<Item> {
    let mut out = Vec::new();
    let mut generic = false;
    let (mut service, mut account) = (None::<String>, None::<String>);
    let mut flush = |generic: bool, s: &mut Option<String>, a: &mut Option<String>| {
        if generic
            && let Some(sv) = s.take()
            && sv.starts_with(SERVICE_PREFIX)
        {
            out.push(Item {
                service: sv,
                account: a.take().unwrap_or_default(),
            });
        }
        *s = None;
        *a = None;
    };
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("keychain:") {
            flush(generic, &mut service, &mut account);
            generic = false;
        } else if let Some(c) = l.strip_prefix("class:") {
            generic = c.trim() == "\"genp\"";
        } else if let Some(v) = l.strip_prefix("\"svce\"<blob>=") {
            service = quoted(v);
        } else if let Some(v) = l.strip_prefix("\"acct\"<blob>=") {
            account = quoted(v);
        }
    }
    flush(generic, &mut service, &mut account);
    out.sort_by(|a, b| (&a.service, &a.account).cmp(&(&b.service, &b.account)));
    out.dedup();
    out
}

fn quoted(v: &str) -> Option<String> {
    v.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .map(str::to_owned)
}

/// The account directories on this computer: `~/.claude` and every
/// `~/.claude-acct-<name>` whose name [`valid_name`] takes (a renamed
/// `.claude-acct-x.old` is not one).
pub fn account_dirs(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    n == ".claude" || n.strip_prefix(".claude-acct-").is_some_and(valid_name)
                })
        })
        .collect();
    out.sort();
    out
}

/// What the keychain measurement says (design 31.9).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Measurement {
    /// The login keychain was listed (macOS's `security` ran and succeeded).
    pub keychain_read: bool,
    /// Claude Code's keychain items, by name.
    pub items: Vec<Item>,
    /// Each account directory, whether it holds a `.credentials.json`, and
    /// whether it is signed in with a subscription ([`signed_in`]).
    pub dirs: Vec<(String, bool, bool)>,
    /// `per-directory`, `shared` or `unknown`.
    pub reading: &'static str,
}

/// Read the measurement from a keychain dump and the account directories;
/// only directories `is_signed_in` accepts count toward the reading, so a
/// directory never signed in does not look like a shared sign-in.
pub fn measure(
    dump: Option<&str>,
    home: &Path,
    is_signed_in: impl Fn(&Path) -> bool,
) -> Measurement {
    let items = dump.map_or_default(parse_dump);
    let dirs: Vec<(String, bool, bool)> = account_dirs(home)
        .into_iter()
        .map(|d| {
            let file = d.join(".credentials.json").is_file();
            (d.display().to_string(), file, is_signed_in(&d))
        })
        .collect();
    let signed: Vec<bool> = dirs.iter().filter(|d| d.2).map(|d| d.1).collect();
    let services: std::collections::BTreeSet<&str> =
        items.iter().map(|i| i.service.as_str()).collect();
    let reading =
        if signed.len() >= 2 && (services.len() >= signed.len() || signed.iter().all(|f| *f)) {
            "per-directory"
        } else if signed.len() >= 2 && services.len() == 1 {
            "shared"
        } else {
            "unknown"
        };
    Measurement {
        keychain_read: dump.is_some(),
        items,
        dirs,
        reading,
    }
}

/// `<security> dump-keychain`: item attributes only (never `-d`), or
/// `None` when it cannot run or fails.
pub fn keychain_dump(security: &str) -> Option<String> {
    Command::new(security)
        .arg("dump-keychain")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// `foremain sessions accounts keychain`: run `security dump-keychain`
/// (names only) and print the measurement.
pub fn keychain(ctx: &Ctx, json: bool) {
    // No `security` (not macOS) or a locked keychain: the measurement still
    // reads each directory's `.credentials.json`.
    let dump = keychain_dump("security");
    let m = measure(dump.as_deref(), &ctx.home, |d| signed_in("claude", d));
    if json {
        crate::output::emit_json(&m);
        return;
    }
    if m.keychain_read {
        println!("Claude Code keychain items ({}):", m.items.len());
    } else {
        println!("Login keychain: not read (no macOS security command, or the keychain is locked)");
    }
    for i in &m.items {
        println!("  {}  account {}", i.service, i.account);
    }
    println!("Account directories ({}):", m.dirs.len());
    for (d, f, signed) in &m.dirs {
        println!(
            "  {d}{}{}",
            if *f { "  .credentials.json" } else { "" },
            if *signed {
                "  signed in"
            } else {
                "  not signed in"
            }
        );
    }
    println!("Reading: {}", m.reading);
    match m.reading {
        "per-directory" => {
            println!(
                "Set capacity.sign_in: per-directory in config.yaml; the keeper then moves sessions between accounts here."
            );
            if cfg!(target_os = "macos") {
                println!(
                    "On macOS it moves a session only when every word after claude is --flag or --flag=value (its command line is read from ps); a session started with a prompt or a separate flag value is not moved, and you are asked instead."
                );
            }
        }
        "shared" => println!(
            "Sign-ins are shared: leave capacity.sign_in unset; at a limit the keeper asks you to /login to another account."
        ),
        _ => println!(
            "Sign in to two account directories (foremain sessions accounts add <name>) and run this again."
        ),
    }
}

/// True when `name` can name an account directory.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
}

/// What a new account directory shares with `~/.claude`: a session is
/// resumed only from the `projects/` it was written to, and live sessions
/// are read from `sessions/`, so a move between accounts needs both shared
/// (design 31.3).
pub const SHARED: &[&str] = &["projects", "sessions"];

/// Link each of [`SHARED`] in `dir` to the same entry of `base`, where
/// `base` has it and `dir` does not. An entry `dir` already has must be
/// that same directory: one of its own is refused, since the keeper
/// cannot move a session to an account whose `projects/` is its own.
pub fn link_shared(dir: &Path, base: &Path) -> Result<(), String> {
    for name in SHARED {
        let (link, target) = (dir.join(name), base.join(name));
        if !target.is_dir() {
            continue;
        }
        if link.symlink_metadata().is_err() {
            std::os::unix::fs::symlink(&target, &link)
                .map_err(|e| format!("{}: {e}", link.display()))?;
        } else if std::fs::canonicalize(&link).ok() != std::fs::canonicalize(&target).ok() {
            return Err(format!(
                "{} is its own directory, not {}\nwhy: the keeper moves a session only between accounts that share {name}/ (design 31.3.1)\nfix: move what it holds into {} and replace it with a link to it, then run this again",
                link.display(),
                target.display(),
                target.display()
            ));
        }
    }
    Ok(())
}

/// The `authMethod` `claude auth status` reports for a subscription
/// sign-in: the name of its sign-in method, not a host.
pub const SUBSCRIPTION: &str = "claude.ai"; // no-personal: allow

/// Whether `<program> auth status` under `dir` reports a subscription
/// sign-in (`authMethod` [`SUBSCRIPTION`]): an API-key or Console sign-in
/// bills per use, so it is never a rotation target.
pub fn signed_in(program: &str, dir: &Path) -> bool {
    Command::new(program)
        .args(["auth", "status"])
        .env("CLAUDE_CONFIG_DIR", dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .is_some_and(|v| {
            v.get("loggedIn").and_then(serde_json::Value::as_bool) == Some(true)
                && v.get("authMethod").and_then(serde_json::Value::as_str) == Some(SUBSCRIPTION)
        })
}

/// `foremain sessions accounts add <name>`: make `~/.claude-acct-<name>`
/// (0700) sharing `projects/` and `sessions/` with `~/.claude`, start
/// `program` in it for its one interactive sign-in, and check it is signed
/// in. The accounts view finds the directory by its name.
pub fn add(ctx: &Ctx, name: &str, program: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(format!(
            "`{name}` cannot name an account\nwhy: it becomes the directory ~/.claude-acct-<name>\nfix: use lowercase letters, digits and -"
        ));
    }
    let dir = ctx.home.join(format!(".claude-acct-{name}"));
    foremain_sys::fsx::ensure_private_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    link_shared(&dir, &ctx.home.join(".claude"))?;
    if !signed_in(program, &dir) {
        let status = Command::new(program)
            .env("CLAUDE_CONFIG_DIR", &dir)
            .status()
            .map_err(|e| {
                format!("{program}: {e}\nwhy: the sign-in runs in Claude Code\nfix: install Claude Code, or name it with --program")
            })?;
        if !status.success() {
            return Err(format!(
                "{program} exited with {status}\nwhy: the sign-in did not finish\nfix: foremain sessions accounts add {name}"
            ));
        }
    }
    if !signed_in(program, &dir) {
        return Err(format!(
            "{} is not signed in\nwhy: Claude Code ended before /login finished\nfix: foremain sessions accounts add {name}, then /login",
            dir.display()
        ));
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r#"keychain: "/Library/Keychains/login.keychain-db"
version: 512
class: "genp"
attributes:
    0x00000007 <blob>="Claude Code-credentials"
    "acct"<blob>="u"
    "svce"<blob>="Claude Code-credentials"
keychain: "/Library/Keychains/login.keychain-db"
version: 512
class: "genp"
attributes:
    "acct"<blob>="u"
    "svce"<blob>="Claude Code-credentials-1a2b3c4d"
keychain: "/Library/Keychains/login.keychain-db"
version: 512
class: "inet"
attributes:
    "acct"<blob>="u"
    "svce"<blob>="Claude Code-credentials-web"
keychain: "/Library/Keychains/login.keychain-db"
class: "genp"
attributes:
    "acct"<blob>="u"
    "svce"<blob>="Some Other App"
"#;

    #[test]
    fn the_dump_yields_claude_code_generic_items_by_name() {
        let items = parse_dump(DUMP);
        let services: Vec<&str> = items.iter().map(|i| i.service.as_str()).collect();
        assert_eq!(
            services,
            [
                "Claude Code-credentials",
                "Claude Code-credentials-1a2b3c4d"
            ]
        );
        assert!(items.iter().all(|i| i.account == "u"));
    }

    #[test]
    fn the_reading_follows_items_and_credential_files() {
        let all = |_: &Path| true;
        let t = tempfile::tempdir().unwrap();
        for d in [".claude", ".claude-acct-work"] {
            std::fs::create_dir_all(t.path().join(d)).unwrap();
        }
        assert_eq!(measure(Some(DUMP), t.path(), all).reading, "per-directory");
        let one = "class: \"genp\"\n    \"svce\"<blob>=\"Claude Code-credentials\"\n";
        assert_eq!(measure(Some(one), t.path(), all).reading, "shared");
        std::fs::write(t.path().join(".claude/.credentials.json"), "{}").unwrap();
        std::fs::write(t.path().join(".claude-acct-work/.credentials.json"), "{}").unwrap();
        assert_eq!(measure(Some(one), t.path(), all).reading, "per-directory");
        let lone = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(lone.path().join(".claude")).unwrap();
        assert_eq!(measure(Some(one), lone.path(), all).reading, "unknown");
        // No keychain (Linux): each directory's .credentials.json decides.
        let linux = measure(None, t.path(), all);
        assert!(!linux.keychain_read);
        assert_eq!(linux.reading, "per-directory");
        // A directory never signed in (a failed add) is not a second
        // sign-in, so one item does not read as shared.
        let first_only = |d: &Path| d.ends_with(".claude");
        assert_eq!(measure(Some(one), t.path(), first_only).reading, "unknown");
        // A renamed directory is not an account directory.
        std::fs::create_dir_all(t.path().join(".claude-acct-x.wrong-account-old")).unwrap();
        assert_eq!(account_dirs(t.path()).len(), 2);
    }

    #[test]
    fn a_new_account_shares_projects_and_sessions_and_must_be_signed_in() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        for d in ["projects", "sessions"] {
            std::fs::create_dir_all(home.join(".claude").join(d)).unwrap();
        }
        // A fake Claude Code whose `auth status` reports a sign-in when the
        // directory holds a file named `in`.
        let prog = t.path().join("claude");
        std::fs::write(
            &prog,
            "#!/bin/sh\nif [ -f \"$CLAUDE_CONFIG_DIR/in\" ]; then echo \"{\\\"loggedIn\\\": true, \\\"authMethod\\\": \\\"$(cat \"$CLAUDE_CONFIG_DIR/in\")\\\"}\"; else echo '{\"loggedIn\": false}'; fi\n",
        )
        .unwrap();
        std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir = home.join(".claude-acct-work");
        std::fs::create_dir_all(&dir).unwrap();
        link_shared(&dir, &home.join(".claude")).unwrap();
        for d in SHARED {
            assert_eq!(
                std::fs::canonicalize(dir.join(d)).unwrap(),
                std::fs::canonicalize(home.join(".claude").join(d)).unwrap()
            );
        }
        // Linking again changes nothing.
        link_shared(&dir, &home.join(".claude")).unwrap();
        let p = prog.to_str().unwrap();
        assert!(!signed_in(p, &dir));
        std::fs::write(dir.join("in"), SUBSCRIPTION).unwrap();
        assert!(signed_in(p, &dir));
        // An API-key or Console sign-in bills per use: not a target.
        std::fs::write(dir.join("in"), "console").unwrap();
        assert!(!signed_in(p, &dir));
        assert!(!signed_in("/nonexistent/claude", &dir));
    }

    #[test]
    fn a_directory_with_its_own_projects_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join(".claude");
        for d in SHARED {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let own = t.path().join(".claude-acct-own");
        std::fs::create_dir_all(own.join("projects")).unwrap();
        let e = link_shared(&own, &base).unwrap_err();
        assert!(e.contains("is its own directory"), "{e}");
    }

    #[test]
    fn the_keychain_is_read_with_security_and_names_only() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        // A fake `security`: prints the dump only for `dump-keychain` with
        // no other argument (never `-d`).
        let fake = t.path().join("security");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\n[ \"$*\" = dump-keychain ] || exit 9\ncat <<'X'\n{DUMP}X\n"),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dump = keychain_dump(fake.to_str().unwrap()).unwrap();
        assert_eq!(parse_dump(&dump).len(), 2);
        // A locked keychain (the command fails) or no `security` at all.
        let locked = t.path().join("locked");
        std::fs::write(&locked, "#!/bin/sh\nexit 51\n").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(keychain_dump(locked.to_str().unwrap()), None);
        assert_eq!(keychain_dump("/nonexistent/security"), None);
    }

    #[test]
    fn account_names_are_plain() {
        assert!(valid_name("work-2"));
        assert!(!valid_name("Work"));
        assert!(!valid_name("../x"));
        assert!(!valid_name("-x"));
        assert!(!valid_name(""));
    }
}
