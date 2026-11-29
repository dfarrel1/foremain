//! foremAIn's harness-neutral core.
//!
//! This crate holds models and decisions only. It never touches the
//! filesystem, network, clock or processes: every fact it needs comes in as an
//! argument, so the same code runs natively and inside `foremain.wasm`
//! (design section 7.1).

pub mod doctor;
pub mod personal;

/// The foremAIn version, shared by the CLI, the daemon and the wasm module.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The words every unbuilt command prints (design section 8.1).
pub const NOT_BUILT: &str = "designed, not built";
