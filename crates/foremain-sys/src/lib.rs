//! foremAIn's operating-system edge, shared by every crate so each rule has
//! one implementation:
//!
//! - [`paths`]: the XDG base directories and foremAIn's directory in each,
//!   from one environment snapshot.
//! - [`fsx`]: atomic writes with an explicit durability, private files and
//!   directories, logs capped by size, and reads with a size limit.
//! - [`proc`]: child processes with a timeout and collected output.
//!
//! Nothing here knows about sessions, guards or harnesses.
//!
//! foremAIn is Unix-only (Linux and macOS): the crates use process groups,
//! file modes and `exec` with no fallback, so a non-Unix build stops here.

#[cfg(not(unix))]
compile_error!("foremAIn supports Unix only (Linux and macOS); Windows is not supported");

pub mod fsx;
pub mod paths;
pub mod proc;
