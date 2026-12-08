//! `foremain team`: create a team, invite and admit a person, remove one,
//! and show the team this machine has applied (design 20.3).
//!
//! The directory lives in the team's desired-state repo as
//! `team/directory.json`; `create`, `admit` and `remove` change it in a
//! checkout of that repo and commit the change signed (`git commit -S`, with
//! the person's own signing configuration), and every member's machine
//! applies it through `foremain converge`, which verifies the signature.
//! Key material comes from `abusd` (`keygen` and `tls`), so foremAIn never
//! handles a private key.
//!
//! Joining is two steps. The teammate runs `foremain team join <invite>`,
//! which makes their keys and authority when absent, follows the team's
//! state repo, and writes a join request of public material only. An admin
//! runs `foremain team admit <request>` and pushes.

use std::path::{Path, PathBuf};
use std::process::{Command as Proc, ExitCode};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::team::{Invite, JoinRequest, Machine, Person, TeamDirectory};
use serde_json::Value;

/// The verbs that are built.
pub const BUILT: &[&str] = &[
    "create",
    "invite",
    "join",
    "admit",
    "remove",
    "status",
    "check-members",
    "signers",
];

/// Where a state repo keeps the directory.
const DIRECTORY: &str = "team/directory.json";

fn state_arg() -> Arg {
    Arg::new("state")
        .long("state")
        .value_name("DIR")
        .required(true)
        .help("A checkout of the team's desired-state repo")
}

fn endpoint_arg() -> Arg {
    Arg::new("endpoint")
        .long("endpoint")
        .value_name("ENDPOINT")
        .action(ArgAction::Append)
        .help("Where this machine's team link listens, as teammates reach it (tls/<address>:<port>); repeat for more")
}

fn forge_login_arg() -> Arg {
    Arg::new("forge-login")
        .long("forge-login")
        .value_name("FORGE=LOGIN")
        .action(ArgAction::Append)
        .help("Your login on a forge (github=alice); the team's organization check reads it")
}

/// `--forge-login github=alice` into the person's `forge_logins`.
fn forge_logins(m: &ArgMatches, person: &mut Person) -> Result<(), String> {
    for v in m.get_many::<String>("forge-login").into_iter().flatten() {
        let (forge, login) = v
            .split_once('=')
            .filter(|(f, l)| !f.is_empty() && !l.is_empty())
            .ok_or_else(|| format!("--forge-login {v:?} is not FORGE=LOGIN (github=alice)"))?;
        person
            .forge_logins
            .insert(forge.to_owned(), login.to_owned());
    }
    Ok(())
}

/// Whether `person` is an active member of the directory's organization:
/// `Ok(None)` when the directory names none.
fn org_membership(d: &TeamDirectory, person: &Person, dir: &Path) -> Result<Option<bool>, String> {
    let Some(o) = &d.organization else {
        return Ok(None);
    };
    let login = person.forge_logins.get(&o.forge).ok_or_else(|| {
        format!(
            "{} has no {} login, and team {} admits only members of {}:{}\n  fix: the person joins again with --forge-login {}=<login>",
            person.handle, o.forge, d.team, o.forge, o.name, o.forge
        )
    })?;
    let forge = foremain_forge::for_organization(&o.forge, o.url.as_deref(), &o.name, dir, &|k| {
        std::env::var(k).ok()
    })
    .map_err(|e| e.to_string())?;
    forge
        .org_member(&o.name, login)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// The `team` command tree.
pub fn command() -> Command {
    Command::new("team")
        .about("A team of people, each with their own party, machines and agents (design 20)")
        .subcommand_required(true)
        .subcommand(
            Command::new("create")
                .about("Write the first team directory, with you as its admin, and commit it signed")
                .arg(Arg::new("name").required(true).value_name("NAME"))
                .arg(state_arg())
                .arg(endpoint_arg())
                .arg(
                    Arg::new("organization")
                        .long("organization")
                        .value_name("FORGE:NAME")
                        .help("Admit only active members of this organization (github:acme, forgejo:acme); design 39.9"),
                )
                .arg(
                    Arg::new("organization-url")
                        .long("organization-url")
                        .value_name("URL")
                        .help("The organization's forge address (Forgejo, Gitea, GitHub Enterprise)"),
                )
                .arg(forge_login_arg()),
        )
        .subcommand(
            Command::new("invite")
                .about("Write an invite for a person: the team, its state repo and its allowed signers")
                .arg(Arg::new("handle").required(true).value_name("HANDLE"))
                .arg(state_arg())
                .arg(Arg::new("out").long("out").value_name("FILE").help("Write it here [default: standard output]")),
        )
        .subcommand(
            Command::new("join")
                .about("Join from an invite: make your keys when absent, follow the team's state repo, write a join request")
                .arg(Arg::new("invite").required(true).value_name("INVITE"))
                .arg(endpoint_arg())
                .arg(forge_login_arg())
                .arg(Arg::new("out").long("out").value_name("FILE").help("Write the request here [default: team-join-<handle>.json]"))
                .arg(
                    Arg::new("no-converge")
                        .long("no-converge")
                        .action(ArgAction::SetTrue)
                        .help("Do not set up foremain converge for the team's state repo"),
                ),
        )
        .subcommand(
            Command::new("admit")
                .about("Add the person and machine of a join request to the directory and commit it signed")
                .arg(Arg::new("request").required(true).value_name("REQUEST"))
                .arg(state_arg()),
        )
        .subcommand(
            Command::new("remove")
                .about("Remove a person and their machines from the directory and commit it signed")
                .arg(Arg::new("handle").required(true).value_name("HANDLE"))
                .arg(state_arg()),
        )
        .subcommand(
            Command::new("check-members")
                .about("Whether every person in the directory is still an active member of its organization (design 39.9); exit 1 when one is not")
                .arg(Arg::new("state").long("state").value_name("CHECKOUT").help("Read the directory from this checkout of the team's state repo [default: the applied directory]"))
                .arg(Arg::new("json").long("json").action(ArgAction::SetTrue)),
        )
        .subcommand(
            Command::new("signers")
                .about("Build the state repo's allowed signers from the SSH signing keys the directory's people publish on the organization's forge (design 39.9); a dry run until --apply")
                .arg(state_arg())
                .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Write the file and commit it signed")),
        )
        .subcommand(
            Command::new("status")
                .about("The team this machine has applied: members, machines, and whether this party is one")
                .arg(Arg::new("json").long("json").action(ArgAction::SetTrue))
                .arg(
                    Arg::new("removed")
                        .long("removed")
                        .value_name("PARTY")
                        .help("What a party no longer in the directory held: what it could have received, what it sent, the claims and open asks it still has (design 39.5 C12)"),
                ),
        )
}

fn fail(verb: &str, msg: &str) -> ExitCode {
    eprintln!("foremain team {verb}: {msg}");
    ExitCode::from(1)
}

fn s<'a>(m: &'a ArgMatches, k: &str) -> &'a str {
    m.get_one::<String>(k).map_or("", String::as_str)
}

/// Run `foremain team`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let Some((verb, vm)) = m.subcommand() else {
        return ExitCode::from(2);
    };
    let r = match verb {
        "create" => create(vm),
        "invite" => invite(vm),
        "join" => join(vm),
        "admit" => admit(vm),
        "remove" => remove(vm),
        "signers" => signers(vm),
        "status" => status(vm),
        "check-members" => {
            return match check_members(vm) {
                Ok((out, all_members)) => {
                    print!("{out}");
                    if all_members {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(e) => fail(verb, &e),
            };
        }
        _ => return ExitCode::from(2),
    };
    match r {
        Ok(out) => {
            print!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => fail(verb, &e),
    }
}

// ---------- this machine ----------

/// The `abusd` next to this `foremain`, else the one on PATH.
fn abusd() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|e| e.with_file_name("abusd"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("abusd"))
}

fn abusd_run(args: &[&str]) -> Result<String, String> {
    let o = Proc::new(abusd()).args(args).output().map_err(|e| {
        format!("run abusd {args:?}: {e}\n  fix: install abusd beside foremain or on PATH")
    })?;
    if !o.status.success() {
        return Err(format!(
            "abusd {args:?} failed: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

fn bus_config_dir() -> Result<PathBuf, String> {
    foremain_bus::Env::from_process()
        .config_dir()
        .map_err(|e| format!("{e:#}"))
}

/// This person and this machine as directory entries, from `abusd keygen`
/// (the machine's signing key) and this party's authority certificate. With
/// `make`, keys, authority and certificate are created when absent.
fn me(endpoints: Vec<String>, make: bool) -> Result<(Person, Machine), String> {
    let env = foremain_bus::Env::from_process();
    let cfg = foremain_bus::location::load_config(&env).map_err(|e| format!("{e:#}"))?;
    if !foremain_core::team::valid_party(&cfg.party) {
        return Err(format!(
            "party {:?} is not set or not valid\n  fix: set party: <name> in {}",
            cfg.party,
            bus_config_dir()?.join("config.yaml").display()
        ));
    }
    let tls = bus_config_dir()?.join("tls");
    if make {
        if !tls.join("ca.crt").exists() {
            abusd_run(&["tls", "ca"])?;
        }
        if !tls.join("machine.crt").exists() {
            abusd_run(&["tls", "request"])?;
            let signed = tls.join("machine-signed.crt");
            abusd_run(&[
                "tls",
                "sign",
                &tls.join("machine.csr").display().to_string(),
                "--out",
                &signed.display().to_string(),
            ])?;
            abusd_run(&["tls", "install", &signed.display().to_string()])?;
        }
    }
    let entry: Value = serde_json::from_str(&abusd_run(&["keygen"])?)
        .map_err(|e| format!("abusd keygen printed no trust entry: {e}"))?;
    let (kid, e) = entry
        .as_object()
        .and_then(|o| o.iter().next())
        .ok_or("abusd keygen printed no trust entry")?;
    let pem = std::fs::read_to_string(tls.join("ca.crt")).map_err(|err| {
        format!(
            "{}: {err}\n  fix: abusd tls ca (or foremain team join, which makes it)",
            tls.join("ca.crt").display()
        )
    })?;
    let fingerprint = foremain_core::team::pem_fingerprint(&pem)
        .ok_or_else(|| format!("{} holds no certificate", tls.join("ca.crt").display()))?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let handle = foremain_bus::identity::owner(&env, &cwd);
    if !foremain_core::team::valid_handle(&handle) {
        return Err(format!(
            "your handle {handle:?} is not a valid handle\n  fix: set FOREMAIN_OWNER to your handle (letters, digits, '.', '_', '-')"
        ));
    }
    let machine = e["machine"]
        .as_str()
        .filter(|m| !m.is_empty())
        .ok_or("abusd keygen printed a trust entry with no machine field")?;
    Ok((
        Person {
            handle,
            party: cfg.party.clone(),
            authority_fingerprint: fingerprint,
            authority_certificate: Some(pem),
            ..Person::default()
        },
        Machine {
            party: cfg.party.clone(),
            key_id: kid.clone(),
            certificate_name: format!("{}.{machine}", cfg.party),
            endpoints,
            public: e["public"].as_str().map(String::from),
        },
    ))
}

fn endpoints(m: &ArgMatches) -> Vec<String> {
    m.get_many::<String>("endpoint")
        .map_or_else(Vec::new, |v| v.cloned().collect())
}

// ---------- the state repo ----------

fn read_directory(state: &Path) -> Result<TeamDirectory, String> {
    let p = state.join(DIRECTORY);
    let text = std::fs::read_to_string(&p).map_err(|e| {
        format!(
            "{}: {e}\n  fix: foremain team create <name> --state {}",
            p.display(),
            state.display()
        )
    })?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

fn git(state: &Path, args: &[&str]) -> Result<String, String> {
    let o = Proc::new("git")
        .arg("-C")
        .arg(state)
        .args(args)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

/// Write the directory and commit it signed. The commit is what every
/// member's convergence verifies, so an unsigned commit is refused here.
/// A built allowed-signers file follows the change: the removed person's
/// keys leave it and an admitted person's published keys join it.
fn commit(state: &Path, d: &TeamDirectory, msg: &str) -> Result<String, String> {
    commit_with(state, d, msg, None)
}

/// [`commit`], with `signers` (the allowed-signers file's path in the repo
/// and its new text) in the same commit.
fn commit_with(
    state: &Path,
    d: &TeamDirectory,
    msg: &str,
    signers: Option<(String, String)>,
) -> Result<String, String> {
    let problems = d.problems();
    if !problems.is_empty() {
        return Err(format!(
            "the directory would have problems: {}",
            problems.join("; ")
        ));
    }
    let p = state.join(DIRECTORY);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut text = serde_json::to_string_pretty(d).map_err(|e| e.to_string())?;
    text.push('\n');
    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
    git(state, &["add", DIRECTORY])?;
    if let Some((rel, text)) = signers {
        let sp = state.join(&rel);
        std::fs::write(&sp, text).map_err(|e| format!("{}: {e}", sp.display()))?;
        git(state, &["add", &rel])?;
    }
    git(state, &["commit", "-q", "-S", "-m", msg]).map_err(|e| {
        format!(
            "{e}\n  why: members apply the directory only from a signed commit (design 22.4)\n  fix: configure commit signing (git config gpg.format ssh; git config user.signingkey <key>) with a key in the repo's allowed signers, then re-run"
        )
    })?;
    git(state, &["rev-parse", "--short", "HEAD"])
}

fn state_dir(m: &ArgMatches) -> PathBuf {
    PathBuf::from(s(m, "state"))
}

// ---------- verbs ----------

fn create(m: &ArgMatches) -> Result<String, String> {
    let state = state_dir(m);
    if state.join(DIRECTORY).exists() {
        return Err(format!(
            "{} already exists; a team has one directory\n  fix: foremain team admit/remove change it",
            state.join(DIRECTORY).display()
        ));
    }
    let (mut person, machine) = me(endpoints(m), true)?;
    forge_logins(m, &mut person)?;
    let handle = person.handle.clone();
    let mut d = TeamDirectory::create(s(m, "name"), person, machine);
    if let Some(o) = m.get_one::<String>("organization") {
        let (forge, name) = o
            .split_once(':')
            .filter(|(f, n)| !f.is_empty() && !n.is_empty())
            .ok_or_else(|| format!("--organization {o:?} is not FORGE:NAME (github:acme)"))?;
        d.organization = Some(foremain_core::team::Organization {
            forge: forge.to_owned(),
            url: m.get_one::<String>("organization-url").cloned(),
            name: name.to_owned(),
        });
    }
    let c = commit(
        &state,
        &d,
        &format!("team {}: create, admin {handle}", d.team),
    )?;
    Ok(format!(
        "created team {} with admin {handle} in {} (commit {c})\n  next: push it, then foremain team invite <handle> --state {}\n",
        d.team,
        state.display(),
        state.display()
    ))
}

fn invite(m: &ArgMatches) -> Result<String, String> {
    let state = state_dir(m);
    let d = read_directory(&state)?;
    let handle = s(m, "handle");
    if !foremain_core::team::valid_handle(handle) {
        return Err(format!("{handle:?} is not a handle"));
    }
    let url = git(&state, &["remote", "get-url", "origin"]).unwrap_or_else(|_| {
        std::fs::canonicalize(&state)
            .unwrap_or_else(|_| state.clone())
            .display()
            .to_string()
    });
    let state_yaml = std::fs::read_to_string(state.join(foremain_core::converge::STATE_FILE)).ok();
    let signers_file = foremain_core::converge::signers_path(state_yaml.as_deref())?;
    let signers = std::fs::read_to_string(state.join(&signers_file))
        .map_err(|e| format!("{}: {e}", state.join(&signers_file).display()))?;
    let inv = Invite {
        schema_version: 1,
        team: d.team,
        handle: handle.to_owned(),
        state: url,
        signers,
    };
    let text = serde_json::to_string_pretty(&inv).map_err(|e| e.to_string())? + "\n";
    match m.get_one::<String>("out") {
        Some(out) => {
            std::fs::write(out, &text).map_err(|e| format!("{out}: {e}"))?;
            Ok(format!(
                "wrote the invite for {handle} to {out}; send it to them\n"
            ))
        }
        None => Ok(text),
    }
}

fn join(m: &ArgMatches) -> Result<String, String> {
    if let Some(why) = crate::doctor::isolation_refusal("foremain team join") {
        return Err(why);
    }
    let path = s(m, "invite");
    let inv: Invite =
        serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?)
            .map_err(|e| format!("{path} is not a team invite: {e}"))?;
    let (mut person, machine) = me(endpoints(m), true)?;
    forge_logins(m, &mut person)?;
    if person.handle != inv.handle {
        return Err(format!(
            "the invite is for {}, and you are {}\n  fix: run it as {} (FOREMAIN_OWNER={}), or ask for an invite for {}",
            inv.handle, person.handle, inv.handle, inv.handle, person.handle
        ));
    }
    let mut out = String::new();
    if !m.get_flag("no-converge") {
        let paths = foremain_sys::paths::Paths::from_process();
        let cfg = paths.config().map_err(|e| e.to_string())?;
        let signers = cfg
            .join("team")
            .join(format!("{}.allowed_signers", inv.team));
        if let Some(d) = signers.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&signers, &inv.signers)
            .map_err(|e| format!("{}: {e}", signers.display()))?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let o = Proc::new(exe)
            .args(["converge", "init", &inv.state, "--signers"])
            .arg(&signers)
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!(
                "foremain converge init {} failed: {}",
                inv.state,
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
        out.push_str(&format!("following the team's state repo {}\n", inv.state));
    }
    let req = JoinRequest {
        schema_version: 1,
        team: inv.team.clone(),
        person,
        machine,
    };
    let file = m
        .get_one::<String>("out")
        .cloned()
        .unwrap_or_else(|| format!("team-join-{}.json", inv.handle));
    let text = serde_json::to_string_pretty(&req).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&file, text).map_err(|e| format!("{file}: {e}"))?;
    let directory = foremain_sys::paths::Paths::from_process()
        .config()
        .map_err(|e| e.to_string())?
        .join("converged/team/directory.json");
    out.push_str(&format!(
        "wrote the join request {file} (public keys and certificates only); send it to a team admin\n\
         add to {}:\n  \"team\": {{\"name\": \"{}\", \"directory\": \"{}\", \"buses\": [\"<bus>\"], \"listen\": {}}}\n\
         once admitted: foremain converge --apply, and abusd applies the directory without a restart\n",
        bus_config_dir()?.join("abusd.json").display(),
        inv.team,
        directory.display(),
        serde_json::to_string(&req.machine.endpoints).unwrap_or_default()
    ));
    Ok(out)
}

fn admit(m: &ArgMatches) -> Result<String, String> {
    let state = state_dir(m);
    let mut d = read_directory(&state)?;
    let path = s(m, "request");
    let req: JoinRequest =
        serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?)
            .map_err(|e| format!("{path} is not a join request: {e}"))?;
    if org_membership(&d, &req.person, &state)? == Some(false) {
        let o = d
            .organization
            .as_ref()
            .map_or_else(String::new, |o| format!("{}:{}", o.forge, o.name));
        return Err(format!(
            "{} is not an active member of {o}, and team {} admits only its members\n  fix: an owner of {o} adds them (with single sign-on where the organization enforces it), then run this again",
            req.person.handle, d.team
        ));
    }
    d.admit(&req)?;
    let signers = follow_signers(&state, &d, &req.person.handle, true)?;
    let c = commit_with(
        &state,
        &d,
        &format!(
            "team {}: admit {} (party {}, machine {})",
            d.team, req.person.handle, req.person.party, req.machine.certificate_name
        ),
        signers,
    )?;
    Ok(format!(
        "admitted {} (party {}) to team {} (commit {c})\n  next: push the state repo; every member converges to it\n",
        req.person.handle, req.person.party, d.team
    ))
}

fn remove(m: &ArgMatches) -> Result<String, String> {
    let state = state_dir(m);
    let mut d = read_directory(&state)?;
    let gone = d.remove(s(m, "handle"))?;
    let signers = follow_signers(&state, &d, &gone.handle, false)?;
    let c = commit_with(
        &state,
        &d,
        &format!(
            "team {}: remove {} (party {})",
            d.team, gone.handle, gone.party
        ),
        signers,
    )?;
    Ok(format!(
        "removed {} (party {}) from team {} (commit {c})\n  next: push the state repo; each daemon refuses {}'s events once it converges, without a restart\n",
        gone.handle, gone.party, d.team, gone.handle
    ))
}

fn status(m: &ArgMatches) -> Result<String, String> {
    let paths = foremain_sys::paths::Paths::from_process();
    let p = paths
        .config()
        .map_err(|e| e.to_string())?
        .join("converged/team/directory.json");
    let text = std::fs::read_to_string(&p).map_err(|e| {
        format!(
            "no team directory applied at {}: {e}\n  fix: foremain team join <invite>, then foremain converge --apply once admitted",
            p.display()
        )
    })?;
    let d: TeamDirectory =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    let env = foremain_bus::Env::from_process();
    if let Some(gone) = m.get_one::<String>("removed") {
        return removed(&env, &d, &p, gone, m.get_flag("json"));
    }
    let party = foremain_bus::location::load_config(&env).map_or_default(|c| c.party);
    let v = d.view(&party);
    if m.get_flag("json") {
        return Ok(serde_json::json!({
            "team": d.team, "space": v.space, "member": v.member, "party": party,
            "members": v.people.iter().map(|(h, p)| serde_json::json!({"handle": h, "party": p})).collect::<Vec<_>>(),
            "machines": d.machines.iter().map(|m| &m.certificate_name).collect::<Vec<_>>(),
            "problems": d.problems(),
        })
        .to_string()
            + "\n");
    }
    let mut out = format!(
        "team {} (space shared/{}); this party {party} is {}\n",
        d.team,
        v.space,
        if v.member { "a member" } else { "not a member" }
    );
    for (h, p) in &v.people {
        let machines: Vec<&str> = d
            .machines
            .iter()
            .filter(|m| &m.party == p)
            .map(|m| m.certificate_name.as_str())
            .collect();
        out.push_str(&format!(
            "  {h}@{p}{}  {}\n",
            if d.admins.contains(h) { " (admin)" } else { "" },
            machines.join(" ")
        ));
    }
    for problem in d.problems() {
        out.push_str(&format!("  PROBLEM {problem}\n"));
    }
    Ok(out)
}

/// `team status --removed <party>`: what a party that left the directory
/// held, from this machine's team space.
fn removed(
    env: &foremain_bus::Env,
    d: &TeamDirectory,
    directory: &Path,
    party: &str,
    json: bool,
) -> Result<String, String> {
    if d.people.iter().any(|p| p.party == party) {
        return Err(format!(
            "{party} is still in team {}'s directory\n  fix: foremain team remove <handle>, push, and converge first",
            d.team
        ));
    }
    // Convergence writes the directory when it applies a commit, so its
    // write time is when this machine stopped sending to the party.
    let removed_at = std::fs::metadata(directory)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .map(|s| foremain_core::time::Timestamp::from_unix(s).to_string());
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let opened = foremain_bus::ops::open(env, &cwd, None).map_err(|e| format!("{e:#}"))?;
    let ns = format!("shared/{}", d.space_name());
    let events = crate::sessions::ask_sync::events(&opened, std::slice::from_ref(&ns));
    let h = foremain_core::removed::held(party, &events, removed_at.as_deref());
    if json {
        return Ok(serde_json::to_string(&h).map_err(|e| e.to_string())? + "\n");
    }
    Ok(foremain_core::removed::render(&h, &d.team))
}

/// `team check-members`: every person against the organization.
fn check_members(m: &ArgMatches) -> Result<(String, bool), String> {
    let (d, dir) = if let Some(st) = m.get_one::<String>("state") {
        let state = PathBuf::from(st);
        (read_directory(&state)?, state)
    } else {
        let paths = foremain_sys::paths::Paths::from_process();
        let p = paths
            .config()
            .map_err(|e| e.to_string())?
            .join("converged/team/directory.json");
        let text = std::fs::read_to_string(&p).map_err(|e| {
            format!(
                "no team directory applied at {}: {e}\n  fix: pass --state <checkout>",
                p.display()
            )
        })?;
        let d: TeamDirectory =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        (d, std::env::current_dir().map_err(|e| e.to_string())?)
    };
    let Some(o) = d.organization.clone() else {
        return Err(format!(
            "team {} names no organization\n  fix: create the team with --organization FORGE:NAME",
            d.team
        ));
    };
    let rows = membership(&d, &o, &dir);
    let bad = rows.iter().filter(|r| r.state != "member").count();
    let out = if m.get_flag("json") {
        serde_json::json!({
            "team": d.team,
            "organization": format!("{}:{}", o.forge, o.name),
            "people": rows.iter().map(|r| serde_json::json!({"handle": r.handle, "login": r.login, "state": r.state, "detail": r.detail})).collect::<Vec<_>>(),
        })
        .to_string()
            + "\n"
    } else {
        let mut t = format!("team {} against {}:{}\n", d.team, o.forge, o.name);
        for r in &rows {
            t.push_str(&format!(
                "  {} ({}): {}\n",
                r.handle,
                r.login.as_deref().unwrap_or("-"),
                r.state
            ));
            if !r.detail.is_empty() {
                t.push_str(&format!("    {}\n", r.detail.lines().next().unwrap_or("")));
            }
        }
        if bad > 0 {
            t.push_str(
                "  next: foremain team remove <handle> for each person no longer a member\n",
            );
        }
        t
    };
    Ok((out, bad == 0))
}

/// One person of the directory against its organization.
struct MemberRow {
    handle: String,
    login: Option<String>,
    /// `member`, `not a member`, `no login` or `unknown`.
    state: &'static str,
    /// Why, for `no login` and `unknown`.
    detail: String,
}

/// Every person of `d` against the organization `o`.
fn membership(
    d: &TeamDirectory,
    o: &foremain_core::team::Organization,
    dir: &Path,
) -> Vec<MemberRow> {
    d.people
        .iter()
        .map(|p| {
            let (state, detail) = match org_membership(d, p, dir) {
                Ok(Some(true)) => ("member", String::new()),
                Ok(_) => ("not a member", String::new()),
                Err(e) if !p.forge_logins.contains_key(&o.forge) => ("no login", e),
                Err(e) => ("unknown", e),
            };
            MemberRow {
                handle: p.handle.clone(),
                login: p.forge_logins.get(&o.forge).cloned(),
                state,
                detail,
            }
        })
        .collect()
}

/// Whether `team.membership_check` is on in the user config.
pub(crate) fn membership_check_on(config_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(config_dir.join("foremain/config.yaml")) else {
        return false;
    };
    let Ok(v) = serde_norway::from_str::<serde_norway::Value>(&text) else {
        return false;
    };
    match v.get("team").and_then(|t| t.get("membership_check")) {
        Some(serde_norway::Value::Bool(b)) => *b,
        Some(serde_norway::Value::String(s)) => matches!(s.as_str(), "on" | "true"),
        _ => false,
    }
}

/// The ask raised on an admin's queue when `r` has left the organization.
fn departure_ask(
    ctx: &crate::sessions::ctx::Ctx,
    d: &TeamDirectory,
    org: &str,
    r: &MemberRow,
    attribution: foremain_core::team::Attribution,
) -> foremain_core::ask::Raise {
    foremain_core::ask::Raise {
        harness: "foremain".into(),
        session_id: format!("keeper-membership-{}", r.handle),
        session: "keeper".into(),
        machine: ctx.machine.clone(),
        repo: None,
        title: format!("{} is no longer a member of {org}", r.handle),
        why: format!(
            "Team {} admits only members of {org}, and {} ({}) is not one any more. They stay in the team directory, with their machines' keys and the team link, until an admin removes them: foremain team remove {} --state <checkout of the team's state repo>, then push.",
            d.team,
            r.handle,
            r.login.as_deref().unwrap_or("-"),
            r.handle
        ),
        options: vec![
            "*Remove them from the team".into(),
            "Keep them for now".into(),
        ],
        if_silent: format!(
            "{} stays in team {}'s directory and keeps the team link.",
            r.handle, d.team
        ),
        attribution,
        route: "self".into(),
    }
}

/// The keeper's daily membership check (design 39.9). With
/// `team.membership_check: on` in the user config, on a machine whose
/// person is an admin of the applied directory, once a day: every person
/// against the directory's organization, and one ask to this admin for
/// each person no longer a member. A departure is asked about once; the
/// person who removes them from the directory, or who rejoins the
/// organization, clears it. Returns the lines for the keeper's log.
pub fn keeper_pass(ctx: &crate::sessions::ctx::Ctx) -> Vec<String> {
    let config_dir = ctx
        .env
        .get("XDG_CONFIG_HOME")
        .filter(|s| s.starts_with('/'))
        .map_or_else(|| ctx.home.join(".config"), PathBuf::from);
    if !membership_check_on(&config_dir) {
        return Vec::new();
    }
    let mark = ctx.keeper_dir().join("team-members.last");
    let today = foremain_core::time::utc_seconds(ctx.now)[..10].to_owned();
    if std::fs::read_to_string(&mark).is_ok_and(|t| t.trim() == today) {
        return Vec::new();
    }
    let Ok(text) =
        std::fs::read_to_string(config_dir.join("foremain/converged/team/directory.json"))
    else {
        return Vec::new();
    };
    let d: TeamDirectory = match serde_json::from_str(&text) {
        Ok(d) => d,
        Err(e) => return vec![format!("team membership check: the applied directory: {e}")],
    };
    let me = foremain_bus::identity::owner(&ctx.env, &ctx.home);
    if !d.admins.contains(&me) {
        return Vec::new();
    }
    let Some(o) = d.organization.clone() else {
        return Vec::new();
    };
    // Marked before the forge is asked: a check that fails is logged and
    // tried again tomorrow, never in a loop.
    if let Err(e) = std::fs::create_dir_all(ctx.keeper_dir())
        .and_then(|()| crate::hook::state::write_private(&mark, today.as_bytes()))
    {
        return vec![format!("team membership check: {}: {e}", mark.display())];
    }
    let org = format!("{}:{}", o.forge, o.name);
    let rows = membership(&d, &o, &ctx.home);
    let asked_path = ctx.keeper_dir().join("team-members.asked");
    let mut asked: std::collections::BTreeSet<String> = std::fs::read_to_string(&asked_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    // Forget a departure once it is resolved: the person was removed, or
    // is a member again.
    asked.retain(|h| {
        rows.iter()
            .any(|r| &r.handle == h && r.state == "not a member")
    });
    let party = foremain_bus::location::load_config(&ctx.env).map_or_default(|c| c.party);
    let mut lines = vec![format!(
        "team {} against {org}: {} of {} are members",
        d.team,
        rows.iter().filter(|r| r.state == "member").count(),
        rows.len()
    )];
    for r in &rows {
        match r.state {
            "not a member" if !asked.contains(&r.handle) => {
                let raise =
                    departure_ask(ctx, &d, &org, r, crate::sessions::attribution(&me, &party));
                match crate::sessions::asks::raise(&ctx.asks(), &raise, ctx.now * 1000) {
                    Ok(a) => {
                        asked.insert(r.handle.clone());
                        lines.push(format!(
                            "{} is no longer a member of {org}; asked {me} ({})",
                            r.handle, a.id
                        ));
                    }
                    Err(e) => lines.push(format!(
                        "team membership check: the ask about {}: {e}",
                        r.handle
                    )),
                }
            }
            "no login" | "unknown" => lines.push(format!(
                "{} ({}): {}: {}",
                r.handle,
                r.login.as_deref().unwrap_or("-"),
                r.state,
                r.detail.lines().next().unwrap_or("")
            )),
            _ => {}
        }
    }
    let text = serde_json::to_string(&asked).unwrap_or_default();
    if let Err(e) = crate::hook::state::write_private(&asked_path, text.as_bytes()) {
        lines.push(format!(
            "team membership check: {}: {e}",
            asked_path.display()
        ));
    }
    lines
}

// ---------- allowed signers from the forge (design 39.9) ----------

/// The state repo's allowed-signers file: its path in the repo and text.
fn signers_file(state: &Path) -> Result<(String, String), String> {
    let state_yaml = std::fs::read_to_string(state.join(foremain_core::converge::STATE_FILE)).ok();
    let rel = foremain_core::converge::signers_path(state_yaml.as_deref())?;
    let text = std::fs::read_to_string(state.join(&rel)).unwrap_or_default();
    Ok((rel, text))
}

/// The forge of the directory's organization, and the organization.
fn org_forge(
    d: &TeamDirectory,
    dir: &Path,
) -> Result<
    (
        Box<dyn foremain_forge::Forge>,
        foremain_core::team::Organization,
    ),
    String,
> {
    let o = d.organization.clone().ok_or_else(|| {
        format!(
            "team {} names no organization, so there is no forge to read signing keys from\n  fix: create the team with --organization FORGE:NAME",
            d.team
        )
    })?;
    let f = foremain_forge::for_organization(&o.forge, o.url.as_deref(), &o.name, dir, &|k| {
        std::env::var(k).ok()
    })
    .map_err(|e| e.to_string())?;
    Ok((f, o))
}

/// The SSH signing keys `person` publishes on the organization's forge;
/// none without a login there.
fn published_keys(
    forge: &dyn foremain_forge::Forge,
    o: &foremain_core::team::Organization,
    person: &Person,
) -> Result<Vec<String>, String> {
    let Some(login) = person.forge_logins.get(&o.forge) else {
        return Ok(Vec::new());
    };
    forge.signing_keys(login).map_err(|e| {
        format!(
            "the signing keys of {} ({login}) on {}: {e}",
            person.handle, o.forge
        )
    })
}

/// The public key this checkout signs commits with (`user.signingkey`).
fn own_signing_key(state: &Path) -> Result<String, String> {
    let v = git(state, &["config", "user.signingkey"]).map_err(|_| {
        "no user.signingkey in this checkout's git config, so nothing here can sign the change\n  fix: git config gpg.format ssh; git config user.signingkey <key>".to_owned()
    })?;
    let v = v.strip_prefix("key::").unwrap_or(&v).trim().to_owned();
    if let Some(k) = foremain_forge::ssh_key_without_comment(&v) {
        return Ok(k);
    }
    let path = match v.strip_prefix("~/") {
        Some(rest) => {
            std::env::var("HOME").map_or_else(|_| PathBuf::from(&v), |h| Path::new(&h).join(rest))
        }
        None => PathBuf::from(&v),
    };
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    let text = match read(&path) {
        Some(t) if t.contains("PRIVATE KEY") => {
            read(&PathBuf::from(format!("{}.pub", path.display())))
        }
        other => other,
    };
    text.as_deref()
        .and_then(|t| t.lines().find_map(foremain_forge::ssh_key_without_comment))
        .ok_or_else(|| {
            format!(
                "user.signingkey {v} names no SSH public key this command can read\n  fix: point user.signingkey at the key's .pub file"
            )
        })
}

/// Refuse a signers file that would not hold this checkout's own signing
/// key: the next change to the state repo could not be verified.
fn keeps_own_key(state: &Path, text: &str) -> Result<(), String> {
    let mine = own_signing_key(state)?;
    if foremain_core::team::signer_keys(text)
        .values()
        .any(|ks| ks.contains(&mine))
    {
        return Ok(());
    }
    Err(format!(
        "the new allowed signers would not hold the key this checkout signs with ({}), so no later change to the state repo signed with it would be accepted\n  fix: publish that key on the organization's forge as a signing key of your login (GitHub: Settings, SSH and GPG keys, New SSH key, type Signing Key), then run this again",
        mine.split_whitespace().next().unwrap_or("ssh")
    ))
}

/// The allowed-signers file after a membership change, when the state repo
/// keeps a built one: `handle`'s keys read from the forge when admitted,
/// dropped when removed. `None` when the file was not built by `team
/// signers`, which leaves it as it is.
fn follow_signers(
    state: &Path,
    d: &TeamDirectory,
    handle: &str,
    admitted: bool,
) -> Result<Option<(String, String)>, String> {
    let (rel, text) = signers_file(state)?;
    if !foremain_core::team::signers_generated(&text) {
        return Ok(None);
    }
    let keys = if admitted {
        let (forge, o) = org_forge(d, state)?;
        let person = d
            .person(handle)
            .ok_or_else(|| format!("{handle} is not in the directory"))?;
        published_keys(forge.as_ref(), &o, person)?
    } else {
        Vec::new()
    };
    let new = foremain_core::team::signers_with(&text, handle, &keys);
    keeps_own_key(state, &new)?;
    Ok(Some((rel, new)))
}

/// `team signers`: the allowed signers built from every person's published
/// keys; written and committed with `--apply`.
fn signers(m: &ArgMatches) -> Result<String, String> {
    let state = state_dir(m);
    let d = read_directory(&state)?;
    let (forge, o) = org_forge(&d, &state)?;
    let mut people = Vec::new();
    for p in &d.people {
        people.push((p.handle.clone(), published_keys(forge.as_ref(), &o, p)?));
    }
    let (rel, old) = signers_file(&state)?;
    let new = foremain_core::team::signers_text(&people);
    let before = foremain_core::team::signer_keys(&old);
    let after = foremain_core::team::signer_keys(&new);
    let mut out = format!(
        "allowed signers of team {} from {}:{} ({rel})\n",
        d.team, o.forge, o.name
    );
    for p in &d.people {
        let none = std::collections::BTreeSet::new();
        let (was, now) = (
            before.get(&p.handle).unwrap_or(&none),
            after.get(&p.handle).unwrap_or(&none),
        );
        let login = p.forge_logins.get(&o.forge).map_or("-", String::as_str);
        out.push_str(&format!(
            "  {} ({login}): {} key(s){}\n",
            p.handle,
            now.len(),
            match (now.difference(was).count(), was.difference(now).count()) {
                (0, 0) => String::new(),
                (add, gone) => format!(", +{add} -{gone}"),
            }
        ));
    }
    for (principal, ks) in &before {
        if !d.people.iter().any(|p| &p.handle == principal) {
            out.push_str(&format!(
                "  {principal}: not in the directory; {} key(s) leave\n",
                ks.len()
            ));
        }
    }
    keeps_own_key(&state, &new)?;
    if old == new {
        out.push_str("  unchanged\n");
        return Ok(out);
    }
    if !m.get_flag("apply") {
        out.push_str("  dry run: add --apply to write and commit it\n");
        return Ok(out);
    }
    let sp = state.join(&rel);
    std::fs::write(&sp, &new).map_err(|e| format!("{}: {e}", sp.display()))?;
    git(&state, &["add", &rel])?;
    git(
        &state,
        &[
            "commit",
            "-q",
            "-S",
            "-m",
            &format!(
                "team {}: allowed signers from {}:{}",
                d.team, o.forge, o.name
            ),
        ],
    )?;
    let c = git(&state, &["rev-parse", "--short", "HEAD"])?;
    out.push_str(&format!(
        "  wrote {rel} (commit {c}); next: push the state repo\n"
    ));
    Ok(out)
}
