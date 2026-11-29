use super::admission::Admission;
use super::{ApplyError, Artifact, Strategy};
use crate::ledger::Decision;
use crate::scenario::Scenario;
use crate::trace::Payment;

/// Keeps every accepted payment and re-executes the batch in order at settlement.
pub struct OrderedBatch {
    admission: Admission,
    queue: Vec<Payment>,
    settled: Vec<u64>,
}

impl OrderedBatch {
    pub fn new(scenario: &Scenario) -> Self {
        let admission = Admission::new(scenario);
        let settled = admission.balances.clone();
        Self {
            admission,
            queue: Vec::new(),
            settled,
        }
    }
}

fn transfer(balances: &mut [u64], payment: &Payment) -> Result<(), ApplyError> {
    let payer = payment.payer as usize;
    let payee = payment.payee as usize;
    if payer >= balances.len() {
        return Err(ApplyError::UnknownAccount(payment.payer));
    }
    if payee >= balances.len() {
        return Err(ApplyError::UnknownAccount(payment.payee));
    }
    if payer == payee {
        return Err(ApplyError::Malformed);
    }
    let debited = balances[payer]
        .checked_sub(payment.amount)
        .ok_or(ApplyError::Overdraft(payment.payer))?;
    let credited = balances[payee]
        .checked_add(payment.amount)
        .ok_or(ApplyError::Overflow(payment.payee))?;
    balances[payer] = debited;
    balances[payee] = credited;
    Ok(())
}

impl OrderedBatch {
    fn record(&mut self, payment: &Payment, decision: Decision) -> Decision {
        if decision == Decision::Accepted {
            self.queue.push(payment.clone());
        }
        decision
    }
}

impl Strategy for OrderedBatch {
    fn name(&self) -> &'static str {
        "ordered-batch"
    }

    fn submit(&mut self, payment: &Payment) -> Decision {
        let decision = self.admission.admit(payment);
        self.record(payment, decision)
    }

    fn verify_many(&self, payments: &[Payment]) -> Option<Vec<bool>> {
        Some(self.admission.verify_many(payments))
    }

    fn submit_verified(&mut self, payment: &Payment, verified: bool) -> Decision {
        let decision = self.admission.admit_with(payment, || verified);
        self.record(payment, decision)
    }

    fn set_workers(&mut self, workers: u32) {
        self.admission.set_workers(workers);
    }

    fn submit_chunk(&mut self, payments: &[Payment]) -> Vec<Decision> {
        let verified = self.admission.verify_strict_chunk(payments);
        payments
            .iter()
            .zip(verified)
            .map(|(payment, ok)| self.submit_verified(payment, ok))
            .collect()
    }

    fn pending(&self) -> usize {
        self.queue.len()
    }

    fn close(&mut self) -> Option<Artifact> {
        if self.queue.is_empty() {
            return None;
        }
        Some(Artifact::Payments(std::mem::take(&mut self.queue)))
    }

    fn apply(&mut self, artifact: &Artifact) -> Result<(), ApplyError> {
        let Artifact::Payments(payments) = artifact else {
            return Err(ApplyError::WrongArtifact);
        };
        for (index, payment) in payments.iter().enumerate() {
            if let Err(error) = transfer(&mut self.settled, payment) {
                // Undo the applied prefix in reverse so a failed batch leaves no trace.
                for applied in payments[..index].iter().rev() {
                    self.settled[applied.payee as usize] -= applied.amount;
                    self.settled[applied.payer as usize] += applied.amount;
                }
                return Err(error);
            }
        }
        Ok(())
    }

    fn admitted_balances(&self) -> &[u64] {
        &self.admission.balances
    }

    fn settled_balances(&self) -> &[u64] {
        &self.settled
    }

    fn reset(&mut self) {
        self.admission.reset();
        self.queue.clear();
        self.settled.clone_from(&self.admission.balances);
    }
}
