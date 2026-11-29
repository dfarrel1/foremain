//! Handlers that later phases build (design 17). Each is wired into the
//! dispatcher now so the event table of design 9 is complete, and each is a
//! no-op that adds nothing to the outcome until its phase lands.
//!
//! | Handler | Phase |
//! |---|---|
//! | `bus.deliver` | 5 (`foremain-bus`) |
//! | `scratch.stale`, `scratch.watch`, `scratch.remove-own` | 4: `foremain scratch` is built; wiring it into the hook is a follow-up |
//! | `asks.deliver` | 6 |
//! | `verify.check` | 8 (design 15.1) |

use foremain_core::event::{Event, Outcome};

// TODO(phase 5): deliver bus events newer than this session's cursor, framed
// with `handlers::FOREIGN_FRAME`. No-op until foremain-bus lands.
pub fn bus_deliver(_event: &Event, _out: &mut Outcome) {}

// TODO: report stale session temp directories through `foremain scratch`
// (built in phase 4, not yet wired into the hook).
pub fn scratch_stale(_event: &Event, _out: &mut Outcome) {}

// TODO: warn on low disk or a large own temp directory through
// `foremain scratch watch` (built in phase 4, not yet wired into the hook).
pub fn scratch_watch(_event: &Event, _out: &mut Outcome) {}

// TODO: remove this session's temp directory when
// FOREMAIN_SCRATCH_REMOVE_ON_END=1 (off by default), through `foremain
// scratch` (built in phase 4, not yet wired into the hook).
pub fn scratch_remove_own(_event: &Event, _out: &mut Outcome) {}

// TODO(phase 6): deliver answers to this session's asks, framed with
// `handlers::FOREIGN_FRAME`. No-op until `foremain asks` lands.
pub fn asks_deliver(_event: &Event, _out: &mut Outcome) {}

// TODO(phase 8): run the repo's `check:` when files changed since the last
// green run and send the agent back on red (design 15.1). No-op until then.
pub fn verify_check(_event: &Event, _out: &mut Outcome) {}
