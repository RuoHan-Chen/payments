//! The three controlled settlement strategies behind one synchronous lifecycle.
//!
//! Every strategy decides acceptance on its own state; none calls the reference ledger.
//! Timestamps, admission handles and concurrency belong to the benchmark harness.

mod admission;
mod batch;
mod individual;
mod net;

pub use admission::Admission;
pub use batch::OrderedBatch;
pub use individual::Individual;
pub use net::NetClearing;

use crate::ledger::Decision;
use crate::scenario::Scenario;
use crate::trace::Payment;
use sha2::{Digest, Sha256};
use std::fmt;

/// What a close hands to the settlement step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Artifact {
    /// Every accepted payment, in admission order.
    Payments(Vec<Payment>),
    /// One signed balance change per touched account, in account order. Zero changes are omitted.
    NetDeltas(Vec<(u32, i128)>),
    /// The strategy keeps the closed data itself; `apply` settles the close it holds. Used by
    /// adapters whose close type lives outside this crate.
    Held { entries: usize, encoded_len: usize },
}

impl Artifact {
    /// Accepted payments or account rows carried by the artifact.
    pub fn entries(&self) -> usize {
        match self {
            Self::Payments(payments) => payments.len(),
            Self::NetDeltas(deltas) => deltas.len(),
            Self::Held { entries, .. } => *entries,
        }
    }

    /// Size of the canonical encoding: 96 bytes per payment, 20 bytes per account delta, or the
    /// holder's own encoding.
    pub fn encoded_len(&self) -> usize {
        match self {
            Self::Payments(payments) => payments.len() * 96,
            Self::NetDeltas(deltas) => deltas.len() * 20,
            Self::Held { encoded_len, .. } => *encoded_len,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyError {
    WrongArtifact,
    /// Rows out of account order, repeated, or not summing to zero.
    Malformed,
    UnknownAccount(u32),
    Overdraft(u32),
    Overflow(u32),
}

impl fmt::Display for ApplyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongArtifact => formatter.write_str("artifact kind does not match the strategy"),
            Self::Malformed => {
                formatter.write_str("artifact rows are unordered or do not net to zero")
            }
            Self::UnknownAccount(account) => write!(formatter, "unknown account {account}"),
            Self::Overdraft(account) => write!(formatter, "account {account} would go negative"),
            Self::Overflow(account) => write!(formatter, "account {account} would overflow"),
        }
    }
}

impl std::error::Error for ApplyError {}

pub trait Strategy {
    fn name(&self) -> &'static str;

    /// Verifies and admits one payment. Acceptance is final for the caller.
    fn submit(&mut self, payment: &Payment) -> Decision;

    /// Checks the payer signatures of `payments` as a group, without touching ledger state.
    /// Returns `None` when the strategy has no grouped check.
    fn verify_many(&self, _payments: &[Payment]) -> Option<Vec<bool>> {
        None
    }

    /// Admits one payment whose signature check already ran, with result `verified`. Strategies
    /// without a grouped check ignore `verified` and check the payment themselves.
    fn submit_verified(&mut self, payment: &Payment, _verified: bool) -> Decision {
        self.submit(payment)
    }

    /// Configures the worker count for parallel execution. 1 means sequential on the calling thread.
    fn set_workers(&mut self, _workers: u32) {}

    /// Submits a slice of payments in trace order, parallelizing stateless cryptographic work
    /// across the configured workers. Callers must ensure no close boundary falls inside
    /// `payments` (i.e. `payments.len() <= batch_size - self.pending()` when batching).
    fn submit_chunk(&mut self, payments: &[Payment]) -> Vec<Decision> {
        payments
            .iter()
            .map(|payment| self.submit(payment))
            .collect()
    }

    /// Accepted payments not yet covered by a close.
    fn pending(&self) -> usize;

    /// Closes everything admitted so far. Returns `None` when nothing is pending.
    fn close(&mut self) -> Option<Artifact>;

    /// Applies a closed artifact to settled balances, all or nothing.
    fn apply(&mut self, artifact: &Artifact) -> Result<(), ApplyError>;

    /// Balances after every admitted payment, settled or not.
    fn admitted_balances(&self) -> &[u64];

    /// Balances after applied artifacts only.
    fn settled_balances(&self) -> &[u64];

    /// Returns to the initial state of the scenario.
    fn reset(&mut self);
}

pub fn all(scenario: &Scenario) -> Vec<Box<dyn Strategy>> {
    vec![
        Box::new(Individual::new(scenario)),
        Box::new(OrderedBatch::new(scenario)),
        Box::new(NetClearing::new(scenario)),
    ]
}

/// SHA-256 over balances in account order, little-endian. Matches the reference checkpoints.
pub fn hash_balances(balances: &[u64]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for balance in balances {
        hasher.update(balance.to_le_bytes());
    }
    hasher.finalize().into()
}
