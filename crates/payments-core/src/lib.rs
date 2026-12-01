//! Deterministic payment traces and a reference ledger for local studies.

#![forbid(unsafe_code)]

pub mod generator;
pub mod ledger;
pub mod manifest;
pub mod replay;
pub mod scenario;
pub mod strategy;
pub mod trace;

pub use generator::TraceGenerator;
pub use ledger::{Decision, Reason, ReferenceLedger};
pub use manifest::{pair_totals, run, Counts, ManifestEntry, Run};
pub use replay::{replay, Divergence, Report};
pub use scenario::{Scenario, ScenarioError, Workload};
pub use trace::{verifying_keys, Payment, TraceHeader};

#[cfg(test)]
mod strategy_tests;
#[cfg(test)]
mod tests;
