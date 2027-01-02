//! `foremain room adopt <name>` (design 52.10): the process that runs the
//! work a lease was taken for before it started takes that lease over, so
//! that the promise ends when the work does.

use std::fs;

use clap::{Arg, ArgMatches, Command};
use foremain_core::room::{self, Adopted, parse};

use super::line;
use super::take::{caller, text_of};
use crate::tools::common::{refuse_to, write_private};

/// The verb.
pub fn command() -> Command {
    Command::new("adopt")
        .about("The process that runs this command takes over a lease taken with `room take --starting`: the lease then lasts until that process ends")
        .arg(
            Arg::new("name")
                .required(true)
                .value_name("NAME")
                .help("The lease"),
        )
}

/// Run it.
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let name = m.get_one::<String>("name").map_or("", String::as_str);
    let mut no = |what: &str, why: &str, fix: &str| refuse_to(io.err, "room adopt", what, why, fix);
    if !foremain_core::fleet::lane_name_ok(name) {
        return no(
            &format!("{name:?} cannot name a lease"),
            "a name has at most 100 letters, digits, `-`, `_` and `.`, and does not start with `.` or `-`",
            "give the name the lease was taken with",
        );
    }
    let leases = match super::leases_dir(ctx) {
        Ok(d) => d,
        Err(e) => return no("no place for the lease", &e, "set HOME or XDG_STATE_HOME"),
    };
    let by = match caller() {
        Ok(u) => u,
        Err(e) => {
            return no(
                "the process that runs the work cannot be named",
                &e,
                "run it where /proc can be read",
            );
        }
    };
    let Some(room_dir) = leases.parent() else {
        return no(
            "no place for the line",
            "the leases have no parent folder",
            "set HOME or XDG_STATE_HOME",
        );
    };
    let _held = match line::lock(room_dir) {
        Ok(h) => h,
        Err(e) => return no("the line's lock cannot be taken", &e, "adopt it again"),
    };
    let file = leases.join(format!("{name}.json"));
    let old = match fs::read_to_string(&file)
        .map_err(|e| e.to_string())
        .and_then(|t| parse(&t))
    {
        Ok(l) => l,
        Err(e) => {
            return no(
                &format!("no lease {name} to adopt"),
                &format!("{}: {e}", file.display()),
                "take it first with `room take --starting`",
            );
        }
    };
    let new = match room::adopt(&old, &by) {
        Ok(Adopted::Already) => return 0,
        Ok(Adopted::Now(l)) => *l,
        Err(e) => {
            return no(
                &format!("{name} cannot be adopted"),
                &e,
                "take a lease of its own with `room take --until job`",
            );
        }
    };
    let written = text_of(&new)
        .and_then(|t| write_private(&file, &t).map_err(|e| format!("{}: {e}", file.display())));
    if let Err(e) = written {
        return no(&format!("{name} cannot be adopted"), &e, "adopt it again");
    }
    if let room::Until::Job { pid, .. } = new.until {
        crate::say!(io.err, "room adopt: {name} lasts until process {pid} ends");
    }
    0
}
