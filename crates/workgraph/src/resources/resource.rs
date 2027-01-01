//! What a machine has that work takes. Everything that differs between two
//! resources is here; the curve, the attribution and the learning work on
//! amounts and never ask which one they hold.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Something a node takes from its machine.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    /// Disk, GiB.
    Disk,
    /// Memory, GiB.
    Memory,
    /// Processor, cores.
    Processor,
}

impl Resource {
    /// Every resource, in the order they are shown.
    pub const ALL: [Resource; 3] = [Resource::Disk, Resource::Memory, Resource::Processor];

    /// Its key in a graph file.
    pub fn word(self) -> &'static str {
        match self {
            Resource::Disk => "disk",
            Resource::Memory => "memory",
            Resource::Processor => "processor",
        }
    }

    /// Share of the peak held when a run ends, when nothing says otherwise:
    /// files stay, the rest goes with the process.
    pub fn stays(self) -> f64 {
        match self {
            Resource::Disk => 1.0,
            Resource::Memory | Resource::Processor => 0.0,
        }
    }

    /// How far off the plan a reading is still noise (53.4).
    pub fn margin(self) -> f64 {
        match self {
            Resource::Disk | Resource::Memory => 1.0,
            Resource::Processor => 0.5,
        }
    }
}
