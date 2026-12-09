//! How a command prints a result for a program: one `--json` flag and one
//! emitter.

use clap::{Arg, ArgAction};
use foremain_core::schema::Output;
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
    write_json(&mut std::io::stdout(), v);
}

/// Write `v` to `out` as pretty JSON, one document and a newline.
pub fn write_json<T: Serialize + ?Sized>(out: &mut dyn std::io::Write, v: &T) {
    crate::say!(
        out,
        "{}",
        serde_json::to_string_pretty(v).unwrap_or_default()
    );
}

/// `v` as JSON with `schema_version` set from `out` (design 12): the one way
/// a result listed in [`Output`] is stamped.
pub fn stamped<T: Serialize + ?Sized>(out: Output, v: &T) -> serde_json::Value {
    out.stamp(serde_json::to_value(v).unwrap_or_default())
}
