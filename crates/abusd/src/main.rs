//! `abusd`, the agent bus daemon.
//!
//! Placeholder: phase 5 moves the daemon into this crate with unchanged
//! behavior (design 15). Until then every invocation says so and exits 2.

use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!("abusd: {}", foremain_core::NOT_BUILT);
    ExitCode::from(2)
}
