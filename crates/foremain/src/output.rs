//! How a command prints a result for a program: one `--json` flag and one
//! emitter.

use clap::{Arg, ArgAction};
use serde::Serialize;

/// The `--json` flag every command that has a JSON form takes.
pub fn json_flag() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

/// Print `v` as pretty JSON on standard output, one document and a newline.
pub fn emit_json<T: Serialize + ?Sized>(v: &T) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}
