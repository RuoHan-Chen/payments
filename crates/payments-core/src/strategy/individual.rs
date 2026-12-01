use super::admission::Admission;
use super::{ApplyError, Artifact, Strategy};
use crate::ledger::Decision;
use crate::scenario::Scenario;
use crate::trace::Payment;

/// Verifies and settles each payment on its own. There is one state and never anything pending.
pub struct Individual {
    state: Admission,
}

impl Individual {
    pub fn new(scenario: &Scenario) -> Self {
        Self {
            state: Admission::new(scenario),
        }
    }
}

impl Strategy for Individual {
    fn name(&self) -> &'static str {
        "individual"
    }

    fn submit(&mut self, payment: &Payment) -> Decision {
        self.state.admit(payment)
    }

    fn verify_many(&self, payments: &[Payment]) -> Option<Vec<bool>> {
        Some(self.state.verify_many(payments))
    }

    fn submit_verified(&mut self, payment: &Payment, verified: bool) -> Decision {
        self.state.admit_with(payment, || verified)
    }

    fn pending(&self) -> usize {
        0
    }

    fn close(&mut self) -> Option<Artifact> {
        None
    }

    fn apply(&mut self, _artifact: &Artifact) -> Result<(), ApplyError> {
        Err(ApplyError::WrongArtifact)
    }

    fn admitted_balances(&self) -> &[u64] {
        &self.state.balances
    }

    fn settled_balances(&self) -> &[u64] {
        &self.state.balances
    }

    fn reset(&mut self) {
        self.state.reset();
    }
}
