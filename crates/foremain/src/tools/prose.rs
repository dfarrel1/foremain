//! `foremain prose scan FILE...`: the advisory scan of the `unschmuckify`
//! skill. Prints what to look at and always exits 0.

use std::fs;

use clap::{Arg, ArgMatches, Command};
use foremain_core::prose;

/// The `scan` verb.
pub fn command() -> Command {
    Command::new("scan")
        .about(
            "Flag phrases, acronyms and codes a cold reader cannot use; advisory, always exits 0",
        )
        .arg(
            Arg::new("files")
                .value_name("FILE")
                .num_args(1..)
                .required(true)
                .help("Drafts to scan (Markdown, HTML or plain text)"),
        )
}

/// Run `prose scan`.
pub fn run(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    for path in m.get_many::<String>("files").into_iter().flatten() {
        let text = match fs::read(path) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => {
                crate::say!(io.out, "scan: cannot read {path}: {e}");
                continue;
            }
        };
        let findings = prose::scan(&text);
        for f in &findings {
            crate::say!(io.out, "{path}:{}: {}", f.line, f.message);
        }
        if findings.is_empty() {
            crate::say!(io.out, "scan: nothing flagged in {path}");
        } else {
            crate::say!(
                io.out,
                "scan: {} to review in {path} (advisory; a hit that is defined or apt can stay)",
                findings.len()
            );
        }
    }
    0
}
