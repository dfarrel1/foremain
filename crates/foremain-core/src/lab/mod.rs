//! Team experiments (`docs/experiments.md`): team definitions as data and as
//! genomes, the chopsbuster role's rules (`docs/chopsbuster.md`), arm
//! assignment, per-run metrics and fitness, and the statistics of the report.
//!
//! No I/O: the runner in the `foremain` crate reads files, calls models and
//! runs tests, and hands the facts in here.

pub mod chopsbuster;
pub mod experiment;
pub mod metrics;
pub mod rng;
pub mod stats;
pub mod team;
