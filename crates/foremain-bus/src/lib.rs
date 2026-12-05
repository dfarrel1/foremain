//! The agent bus on one computer: bus files, cursors, delivery formatting per
//! harness, the MCP server, and the `abusd` user unit. Shared by the
//! `foremain` CLI; the event model and signatures live in
//! `foremain_core::bus`.
//!
//! This crate never opens a network socket: `abusd` is the only networked
//! component (design 7.1).

pub mod deliver;
pub mod env;
pub mod file;
pub mod hops;
pub mod identity;
pub mod legacy;
pub mod location;
pub mod mcp;
pub mod ops;
pub mod service;
pub mod syncssh;

pub use env::Env;

/// Directory under the XDG state and configuration bases that holds every
/// bus (design 12), shared with today's `abus` and `abusd`.
pub const BUS_DIR: &str = "agent-bus";
