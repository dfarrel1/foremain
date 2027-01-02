//! The record of listed removals (design 52.5), `room/listed.jsonl`: every
//! removal a dry run or a closed round found allowed and did not take, and
//! every one a person found wrong. It opens the way to removal once
//! [`core::LISTED_FIRST`] leases were listed since the last found wrong.

use std::fs;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use foremain_core::room::{self as core, Gate, Lease, Listed, Said};

use crate::repo::{Ctx, Io};
use crate::tools::common::refuse_to;

/// The record beside the leases' folder.
pub(super) fn path(leases: &Path) -> PathBuf {
    leases.with_file_name("listed.jsonl")
}

/// The record in the order written. A line that cannot be read is an
/// error, never skipped: it may say that a removal was wrong.
pub(super) fn read(leases: &Path) -> Result<Vec<Listed>, String> {
    let p = path(leases);
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            serde_json::from_str(l).map_err(|e| format!("{} line {}: {e}", p.display(), i + 1))
        })
        .collect()
}

/// Whether this machine may remove, and in words why not.
pub(super) fn gate(leases: &Path) -> Result<Gate, String> {
    read(leases).map(|r| core::gate(&r))
}

/// What the gate says, for the end of a round.
pub(super) fn words(g: &Result<Gate, String>) -> String {
    match g {
        Ok(Gate::Open) => format!(
            "removal is open: {} removals were listed with none found wrong",
            core::LISTED_FIRST
        ),
        Ok(Gate::Closed { listed, wrong }) => {
            let since = wrong
                .as_ref()
                .map_or(String::new(), |w| format!(" since {w} was found wrong"));
            format!(
                "nothing is removed until {} removals are listed with none found wrong: {listed} so far{since}",
                core::LISTED_FIRST
            )
        }
        Err(e) => format!("nothing is removed: the record of listed removals cannot be read ({e})"),
    }
}

/// Add one line, whole, and synced. The record is never cut short, since a
/// line dropped could be one that found a removal wrong. A removal that
/// cannot be written down is not counted.
pub(super) fn add(leases: &Path, what: Said, l: &Lease, why: &[String]) -> Result<(), String> {
    let line = Listed {
        at: foremain_sys::clock::unix_secs(),
        what,
        lease: l.id.clone(),
        taken_at: l.taken_at,
        folder: l.ending.as_ref().map_or(&l.path, |e| &e.from).clone(),
        why: why.to_vec(),
    };
    write(leases, &line)
}

fn write(leases: &Path, line: &Listed) -> Result<(), String> {
    let p = path(leases);
    let mut text = serde_json::to_vec(&line).map_err(|e| e.to_string())?;
    text.push(b'\n');
    let err = |e: std::io::Error| format!("{}: {e}", p.display());
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&p)
        .map_err(err)?;
    f.write_all(&text).map_err(err)?;
    f.sync_data().map_err(err)
}

/// The `wrong` verb.
pub fn wrong_command() -> Command {
    Command::new("wrong")
        .about("Say that a removal `room end` listed was wrong: nothing is removed on this machine until another hundred are listed with none found wrong")
        .arg(
            Arg::new("lease")
                .value_name("LEASE")
                .required(true)
                .help("The lease whose removal was listed"),
        )
        .arg(
            Arg::new("why")
                .long("why")
                .value_name("TEXT")
                .required(true)
                .help("What its removal would have lost"),
        )
}

/// Run the `wrong` verb. It works whatever `room.end` says.
pub fn wrong(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let id = m.get_one::<String>("lease").map_or("", String::as_str);
    let why = m.get_one::<String>("why").map_or("", |w| w.trim());
    let mut no = |what: &str, why: &str, fix: &str| refuse_to(io.err, "room wrong", what, why, fix);
    if why.is_empty() {
        return no(
            "a removal found wrong needs a reason",
            "--why is empty",
            "say what it would have lost with --why <text>",
        );
    }
    let leases = match super::super::leases_dir(ctx) {
        Ok(d) => d,
        Err(e) => return no("no place for the record", &e, "set HOME or XDG_STATE_HOME"),
    };
    let record = match read(&leases) {
        Ok(r) => r,
        Err(e) => {
            return no(
                "the record of listed removals cannot be read",
                &e,
                "correct or move the file it names",
            );
        }
    };
    let Some(listed) = record
        .iter()
        .rev()
        .find(|r| r.what == Said::Listed && r.lease == id)
    else {
        return no(
            &format!("no removal of {id:?} was listed"),
            &path(&leases).display().to_string(),
            "foremain room end --dry-run lists what would go",
        );
    };
    let line = Listed {
        at: foremain_sys::clock::unix_secs(),
        what: Said::Wrong,
        why: vec![why.to_owned()],
        ..listed.clone()
    };
    if let Err(e) = write(&leases, &line) {
        return no("it was not written down", &e, "say it again");
    }
    crate::say!(io.out, "{}", words(&gate(&leases)));
    0
}
