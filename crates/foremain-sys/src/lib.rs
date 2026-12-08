//! foremAIn's operating-system edge, shared by every crate so each rule has
//! one implementation:
//!
//! - [`clock`]: the wall clock, read in one place.
//! - [`paths`]: the XDG base directories and foremAIn's directory in each,
//!   from one environment snapshot.
//! - [`fsx`]: atomic writes with an explicit durability, private files and
//!   directories, logs capped by size, reads with a size limit, and a file's
//!   modification time.
//! - [`proc`]: child processes with a timeout and collected output.
//!
//! Nothing here knows about sessions, guards or harnesses.

pub mod clock;
pub mod fsx;
pub mod paths;
pub mod proc;
