//! Handlers that later phases build (design 17). Each is wired into the
//! dispatcher now so the event table of design 9 is complete, and each is a
//! no-op that adds nothing to the outcome until its phase lands.
//!
//! | Handler | Phase |
//! |---|---|
//! | `verify.check` | 8 (design 15.1) |

use foremain_core::event::{Event, Outcome};

// TODO(phase 8): run the repo's `check:` when files changed since the last
// green run and send the agent back on red (design 15.1). No-op until then.
pub fn verify_check(_event: &Event, _out: &mut Outcome) {}
