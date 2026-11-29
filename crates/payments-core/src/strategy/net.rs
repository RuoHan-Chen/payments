use super::admission::Admission;
use super::{ApplyError, Artifact, Strategy};
use crate::ledger::Decision;
use crate::scenario::Scenario;
use crate::trace::Payment;
use std::collections::BTreeMap;

/// Sums each account's debits and credits and settles one net change per touched account.
pub struct NetClearing {
    admission: Admission,
    deltas: BTreeMap<u32, i128>,
    pending: usize,
    settled: Vec<u64>,
}

impl NetClearing {
    pub fn new(scenario: &Scenario) -> Self {
        let admission = Admission::new(scenario);
        let settled = admission.balances.clone();
        Self {
            admission,
            deltas: BTreeMap::new(),
            pending: 0,
            settled,
        }
    }
}

fn net_balance(balance: u64, account: u32, delta: i128) -> Result<u64, ApplyError> {
    let updated = i128::from(balance)
        .checked_add(delta)
        .ok_or(ApplyError::Overflow(account))?;
    if updated < 0 {
        return Err(ApplyError::Overdraft(account));
    }
    u64::try_from(updated).map_err(|_| ApplyError::Overflow(account))
}

impl NetClearing {
    fn record(&mut self, payment: &Payment, decision: Decision) -> Decision {
        if decision == Decision::Accepted {
            let amount = i128::from(payment.amount);
            *self.deltas.entry(payment.payer).or_insert(0) -= amount;
            *self.deltas.entry(payment.payee).or_insert(0) += amount;
            self.pending += 1;
        }
        decision
    }
}

impl Strategy for NetClearing {
    fn name(&self) -> &'static str {
        "net-clearing"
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
        self.pending
    }

    fn close(&mut self) -> Option<Artifact> {
        if self.pending == 0 {
            return None;
        }
        self.pending = 0;
        let deltas = std::mem::take(&mut self.deltas);
        Some(Artifact::NetDeltas(
            deltas
                .into_iter()
                .filter(|(_, delta)| *delta != 0)
                .collect(),
        ))
    }

    fn apply(&mut self, artifact: &Artifact) -> Result<(), ApplyError> {
        let Artifact::NetDeltas(deltas) = artifact else {
            return Err(ApplyError::WrongArtifact);
        };
        // Validate every row before writing any, so a bad artifact changes nothing.
        let mut total: i128 = 0;
        let mut previous = None;
        for (account, delta) in deltas {
            let balance = *self
                .settled
                .get(*account as usize)
                .ok_or(ApplyError::UnknownAccount(*account))?;
            if previous.is_some_and(|previous| previous >= *account) {
                return Err(ApplyError::Malformed);
            }
            previous = Some(*account);
            net_balance(balance, *account, *delta)?;
            total = total
                .checked_add(*delta)
                .ok_or(ApplyError::Overflow(*account))?;
        }
        if total != 0 {
            return Err(ApplyError::Malformed);
        }
        for (account, delta) in deltas {
            let balance = &mut self.settled[*account as usize];
            *balance = net_balance(*balance, *account, *delta)?;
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
        self.deltas.clear();
        self.pending = 0;
        self.settled.clone_from(&self.admission.balances);
    }
}
