//! What a machine has that work takes. The kinds are the one list of
//! them, [`foremain_core::resource::Kind`], which the line for room hands
//! out (design 52.10); what a graph needs to know of each kind is here, so
//! the curve, the attribution and the learning work on amounts and never
//! ask which kind they hold.
//!
//! An amount in a graph is GiB for disk and memory and cores for the
//! processor. An account has no takes in a graph yet: validation refuses
//! `takes: account`.

pub use foremain_core::resource::Kind;

/// The kinds a graph says work takes, in the order they are shown.
pub const IN_GRAPH: [Kind; 3] = [Kind::Disk, Kind::Memory, Kind::Processor];

/// Whether a graph's `takes` may name the kind.
pub fn in_graph(k: Kind) -> bool {
    IN_GRAPH.contains(&k)
}

/// Share of the peak held when a run ends, when nothing says otherwise:
/// files stay, the rest goes with the process.
pub fn stays(k: Kind) -> f64 {
    match k {
        Kind::Disk => 1.0,
        Kind::Memory | Kind::Processor | Kind::Account => 0.0,
    }
}

/// How far off the plan a reading is still noise (53.4): GiB of disk or
/// memory, cores of the processor.
pub fn margin(k: Kind) -> f64 {
    match k {
        Kind::Disk | Kind::Memory | Kind::Account => 1.0,
        Kind::Processor => 0.5,
    }
}
