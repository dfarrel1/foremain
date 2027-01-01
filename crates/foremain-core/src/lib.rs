//! foremAIn's harness-neutral core.
//!
//! This crate holds models and decisions only. It never touches the
//! filesystem, network, clock or processes: every fact it needs comes in as an
//! argument, so the same code runs natively and inside `foremain.wasm`
//! (design section 7.1).

pub mod ask;
pub mod ask_bus;
pub mod bus;
pub mod bus_view;
pub mod capacity;
pub mod cards;
pub mod claim;
pub mod closeout;
pub mod code_claims;
pub mod coldstart;
pub mod command;
pub mod config_scan;
pub mod continuity;
pub mod converge;
pub mod converge_peripheral;
pub mod doctor;
pub mod drive;
pub mod effort_ask;
pub mod effort_board;
pub mod effort_html;
pub mod effort_links;
pub mod event;
pub mod fleet;
pub mod fun;
pub mod gates;
pub mod git_text;
pub mod guard;
pub mod handlers;
pub mod harness;
pub mod hunt;
pub mod inchworm_gate;
pub mod issue_claim;
pub mod js;
pub mod lab;
pub mod lens;
pub mod loops;
pub mod map;
pub mod marker;
pub mod marker_keys;
pub mod memory;
pub mod narrate;
pub mod overlap;
pub mod path;
pub mod peripheral;
pub mod peripheral_drift;
pub mod peripheral_resources;
pub mod personal;
pub mod placement;
pub mod prose;
pub mod reap;
pub mod records;
pub mod recover;
pub mod redact;
pub mod refusal;
pub mod removed;
pub mod resubmit;
pub mod retention;
pub mod resource;
pub mod room;
pub mod room_warning;
pub mod runtime_priors;
pub mod schema;
pub mod scratch;
pub mod session;
pub mod session_view;
pub mod stalled;
pub mod status_board;
pub mod team;
pub mod time;
pub mod track;
pub mod track_rules;
pub mod user_config;
pub mod verify;
pub mod yaml;

/// The foremAIn version, shared by the CLI, the daemon and the wasm module.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The words every unbuilt command prints (design section 8.1).
pub const NOT_BUILT: &str = "designed, not built";
