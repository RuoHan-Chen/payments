use crate::generator::TraceGenerator;
use crate::ledger::{Decision, Reason, ReferenceLedger};
use crate::scenario::Scenario;
use crate::trace::{Payment, TraceHeader};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub accepted: u64,
    pub duplicate: u64,
    pub invalid_signature: u64,
    pub out_of_order: u64,
    pub insufficient_funds: u64,
    pub malformed: u64,
}

impl Counts {
    pub fn record(&mut self, decision: Decision) {
        match decision {
            Decision::Accepted => self.accepted += 1,
            Decision::Rejected(Reason::Duplicate) => self.duplicate += 1,
            Decision::Rejected(Reason::InvalidSignature) => self.invalid_signature += 1,
            Decision::Rejected(Reason::OutOfOrder) => self.out_of_order += 1,
            Decision::Rejected(Reason::InsufficientFunds) => self.insufficient_funds += 1,
            Decision::Rejected(Reason::Malformed) => self.malformed += 1,
        }
    }

    pub fn rejected(&self) -> u64 {
        self.duplicate
            + self.invalid_signature
            + self.out_of_order
            + self.insufficient_funds
            + self.malformed
    }

    pub fn total(&self) -> u64 {
        self.accepted + self.rejected()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    /// Zero-based trace position.
    pub position: u64,
    pub id: u64,
    pub decision: Decision,
    pub payer_balance: u64,
    pub payee_balance: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub header: TraceHeader,
    pub trace_checksum: [u8; 32],
    pub manifest: Vec<ManifestEntry>,
    /// Checkpoint positions count records processed; the final state is always included.
    pub checkpoints: Vec<(u64, [u8; 32])>,
    pub final_hash: [u8; 32],
    pub counts: Counts,
}

pub fn run(scenario: &Scenario) -> Run {
    scenario
        .validate()
        .expect("scenario must be valid before running a trace");
    let header = TraceHeader::from_scenario(scenario);
    let mut generator = TraceGenerator::new(scenario);
    let mut ledger = ReferenceLedger::new(scenario);
    let mut trace_hasher = Sha256::new();
    let mut manifest = Vec::with_capacity(scenario.payments as usize);
    let mut checkpoints = Vec::new();
    let mut counts = Counts::default();

    for (index, payment) in generator.by_ref().enumerate() {
        let position = index as u64;
        let decision = ledger.apply(&payment);
        counts.record(decision);
        trace_hasher.update(payment.canonical_bytes());
        manifest.push(ManifestEntry {
            position,
            id: payment.id,
            decision,
            payer_balance: ledger.balances()[payment.payer as usize],
            payee_balance: ledger.balances()[payment.payee as usize],
        });
        let processed = position + 1;
        if processed.is_multiple_of(scenario.checkpoint_interval) {
            checkpoints.push((processed, ledger.state_hash()));
        }
    }

    let final_hash = ledger.state_hash();
    if checkpoints.last().map(|(position, _)| *position) != Some(scenario.payments) {
        checkpoints.push((scenario.payments, final_hash));
    }

    Run {
        header,
        trace_checksum: trace_hasher.finalize().into(),
        manifest,
        checkpoints,
        final_hash,
        counts,
    }
}

pub fn pair_totals<I>(trace: I, manifest: &[ManifestEntry]) -> BTreeMap<(u32, u32), (u64, u64)>
where
    I: IntoIterator<Item = Payment>,
{
    let mut totals: BTreeMap<(u32, u32), (u64, u64)> = BTreeMap::new();
    let mut trace = trace.into_iter();
    for (position, entry) in manifest.iter().enumerate() {
        let payment = trace
            .next()
            .expect("manifest and trace must have equal lengths");
        assert_eq!(entry.position, position as u64);
        assert_eq!(entry.id, payment.id);
        if entry.decision == Decision::Accepted {
            let total = totals
                .entry((payment.payer, payment.payee))
                .or_insert((0, 0));
            total.0 = total
                .0
                .checked_add(payment.amount)
                .expect("pair amount total overflowed u64");
            total.1 = total.1.checked_add(1).expect("pair count overflowed u64");
        }
    }
    assert!(
        trace.next().is_none(),
        "manifest and trace must have equal lengths"
    );
    totals
}
