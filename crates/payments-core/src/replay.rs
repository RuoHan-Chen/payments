//! Replays a scenario through one strategy and checks it against the reference run.

use crate::generator::TraceGenerator;
use crate::ledger::Decision;
use crate::manifest::{Counts, Run};
use crate::scenario::Scenario;
use crate::strategy::{hash_balances, ApplyError, Strategy};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub strategy: &'static str,
    /// Configured accepted payments per close.
    pub batch_size: usize,
    pub counts: Counts,
    pub closes: u64,
    /// Accepted payments in the last close; smaller than `batch_size` when the trace ends mid-batch.
    pub final_batch_size: usize,
    pub artifact_entries: u64,
    pub artifact_bytes: u64,
    /// Reference checkpoints matched by balances after admission.
    pub admitted_checkpoints_matched: usize,
    /// Reference checkpoints that fell on a close boundary and matched settled balances.
    pub settled_checkpoints_matched: usize,
    pub final_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Divergence {
    TraceLength {
        expected: usize,
        actual: u64,
    },
    TraceChecksum,
    PaymentId {
        position: u64,
    },
    Decision {
        position: u64,
        expected: Decision,
        actual: Decision,
    },
    PostBalance {
        position: u64,
    },
    AdmittedCheckpoint {
        position: u64,
    },
    SettledCheckpoint {
        position: u64,
    },
    SettledLagsAdmitted {
        position: u64,
    },
    Apply {
        position: u64,
        error: ApplyError,
    },
    FinalState,
    Conservation,
}

impl fmt::Display for Divergence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for Divergence {}

struct Settlement {
    closes: u64,
    final_batch_size: usize,
    artifact_entries: u64,
    artifact_bytes: u64,
}

fn settle(
    strategy: &mut dyn Strategy,
    position: u64,
    totals: &mut Settlement,
) -> Result<(), Divergence> {
    let pending = strategy.pending();
    let Some(artifact) = strategy.close() else {
        return Ok(());
    };
    strategy
        .apply(&artifact)
        .map_err(|error| Divergence::Apply { position, error })?;
    if strategy.pending() != 0 || strategy.settled_balances() != strategy.admitted_balances() {
        return Err(Divergence::SettledLagsAdmitted { position });
    }
    totals.closes += 1;
    totals.final_batch_size = pending;
    totals.artifact_entries += artifact.entries() as u64;
    totals.artifact_bytes += artifact.encoded_len() as u64;
    Ok(())
}

/// Resets the strategy, replays the scenario's trace and closes after every `batch_size`
/// accepted payments, with one final partial close.
///
/// The strategy must make the reference decision at every position, leave the reference
/// post-balances on the payer and payee, match every checkpoint hash and settle to the
/// reference final state.
pub fn replay(
    strategy: &mut dyn Strategy,
    scenario: &Scenario,
    reference: &Run,
    batch_size: usize,
) -> Result<Report, Divergence> {
    assert!(batch_size > 0, "batch_size must be positive");
    strategy.reset();
    let mut counts = Counts::default();
    let mut trace_hasher = Sha256::new();
    let mut totals = Settlement {
        closes: 0,
        final_batch_size: 0,
        artifact_entries: 0,
        artifact_bytes: 0,
    };
    let mut checkpoints = reference.checkpoints.iter().peekable();
    let mut admitted_checkpoints_matched = 0;
    let mut settled_checkpoints_matched = 0;
    let mut processed = 0_u64;

    for payment in TraceGenerator::new(scenario) {
        let position = processed;
        let Some(entry) = reference.manifest.get(position as usize) else {
            return Err(Divergence::TraceLength {
                expected: reference.manifest.len(),
                actual: position + 1,
            });
        };
        trace_hasher.update(payment.canonical_bytes());
        if entry.id != payment.id {
            return Err(Divergence::PaymentId { position });
        }
        let decision = strategy.submit(&payment);
        if decision != entry.decision {
            return Err(Divergence::Decision {
                position,
                expected: entry.decision,
                actual: decision,
            });
        }
        counts.record(decision);
        let admitted = strategy.admitted_balances();
        if admitted.get(payment.payer as usize) != Some(&entry.payer_balance)
            || admitted.get(payment.payee as usize) != Some(&entry.payee_balance)
        {
            return Err(Divergence::PostBalance { position });
        }
        if strategy.pending() >= batch_size {
            settle(strategy, position, &mut totals)?;
        }
        processed += 1;

        if let Some((_, hash)) = checkpoints.next_if(|(at, _)| *at == processed) {
            if hash_balances(strategy.admitted_balances()) != *hash {
                return Err(Divergence::AdmittedCheckpoint {
                    position: processed,
                });
            }
            admitted_checkpoints_matched += 1;
            if strategy.pending() == 0 {
                if hash_balances(strategy.settled_balances()) != *hash {
                    return Err(Divergence::SettledCheckpoint {
                        position: processed,
                    });
                }
                settled_checkpoints_matched += 1;
            }
        }
    }

    if processed as usize != reference.manifest.len() {
        return Err(Divergence::TraceLength {
            expected: reference.manifest.len(),
            actual: processed,
        });
    }
    let checksum: [u8; 32] = trace_hasher.finalize().into();
    if checksum != reference.trace_checksum {
        return Err(Divergence::TraceChecksum);
    }
    settle(strategy, processed, &mut totals)?;
    let final_hash = hash_balances(strategy.settled_balances());
    if final_hash != reference.final_hash || counts != reference.counts {
        return Err(Divergence::FinalState);
    }
    let expected_total = u128::from(scenario.initial_balance) * u128::from(scenario.accounts);
    let settled_total: u128 = strategy
        .settled_balances()
        .iter()
        .map(|balance| u128::from(*balance))
        .sum();
    if settled_total != expected_total {
        return Err(Divergence::Conservation);
    }

    Ok(Report {
        strategy: strategy.name(),
        batch_size,
        counts,
        closes: totals.closes,
        final_batch_size: totals.final_batch_size,
        artifact_entries: totals.artifact_entries,
        artifact_bytes: totals.artifact_bytes,
        admitted_checkpoints_matched,
        settled_checkpoints_matched,
        final_hash: hex::encode(final_hash),
    })
}
