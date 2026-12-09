//! foremAIn's operating-system edge, shared by every crate so each rule has
//! one implementation:
//!
//! - [`clock`]: the wall clock, read in one place.
//! - [`ctx`]: the surroundings of one command run (environment, working
//!   directory, time, host), read once, and the table of `FOREMAIN_*` names.
//! - [`paths`]: the XDG base directories and foremAIn's directory in each,
//!   from one environment snapshot.
//! - [`fsx`]: atomic writes with an explicit durability, private files and
//!   directories, logs capped by size, reads with a size limit, and a file's
//!   modification time.
//! - [`proc`]: child processes with a timeout and collected output.
//! - [`service`]: the launchd agents and systemd user units foremAIn
//!   installs, from one generator.
//!
//! Nothing here knows about sessions, guards or harnesses.
//!
//! foremAIn is Unix-only (Linux and macOS): the crates use process groups,
//! file modes and `exec` with no fallback, so a non-Unix build stops here.

#[cfg(not(unix))]
compile_error!("foremAIn supports Unix only (Linux and macOS); Windows is not supported");

pub mod clock;
pub mod ctx;
pub mod fsx;
pub mod paths;
pub mod proc;
pub mod service;
