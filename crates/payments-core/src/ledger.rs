use crate::scenario::Scenario;
use crate::trace::{verifying_keys, Payment};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Duplicate,
    InvalidSignature,
    OutOfOrder,
    InsufficientFunds,
    Malformed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "reason", rename_all = "snake_case")]
pub enum Decision {
    Accepted,
    Rejected(Reason),
}

/// Applies accepted credits immediately, so later payments in trace order can spend them.
pub struct ReferenceLedger {
    balances: Vec<u64>,
    next_seq: Vec<u64>,
    seen_ids: HashSet<u64>,
    verifying_keys: Vec<VerifyingKey>,
}

impl ReferenceLedger {
    pub fn new(scenario: &Scenario) -> Self {
        scenario
            .validate()
            .expect("scenario must be valid before creating a ledger");
        Self {
            balances: vec![scenario.initial_balance; scenario.accounts as usize],
            next_seq: vec![0; scenario.accounts as usize],
            seen_ids: HashSet::new(),
            verifying_keys: verifying_keys(scenario),
        }
    }

    pub fn apply(&mut self, payment: &Payment) -> Decision {
        if !self.seen_ids.insert(payment.id) {
            return Decision::Rejected(Reason::Duplicate);
        }

        let payer = payment.payer as usize;
        let payee = payment.payee as usize;
        if payer >= self.balances.len() || payee >= self.balances.len() {
            return Decision::Rejected(Reason::Malformed);
        }
        let signature = Signature::from_bytes(&payment.signature);
        if self.verifying_keys[payer]
            .verify_strict(&payment.signing_message(), &signature)
            .is_err()
        {
            return Decision::Rejected(Reason::InvalidSignature);
        }
        if payer == payee || payment.amount == 0 {
            return Decision::Rejected(Reason::Malformed);
        }
        if payment.seq != self.next_seq[payer] {
            return Decision::Rejected(Reason::OutOfOrder);
        }
        let payer_balance = self.balances[payer];
        let Some(payer_balance_after) = payer_balance.checked_sub(payment.amount) else {
            return Decision::Rejected(Reason::InsufficientFunds);
        };
        let Some(payee_balance) = self.balances[payee].checked_add(payment.amount) else {
            return Decision::Rejected(Reason::Malformed);
        };
        let Some(next_seq) = self.next_seq[payer].checked_add(1) else {
            return Decision::Rejected(Reason::Malformed);
        };

        self.balances[payer] = payer_balance_after;
        self.balances[payee] = payee_balance;
        self.next_seq[payer] = next_seq;
        Decision::Accepted
    }

    pub fn state_hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for balance in &self.balances {
            hasher.update(balance.to_le_bytes());
        }
        hasher.finalize().into()
    }

    pub fn balances(&self) -> &[u64] {
        &self.balances
    }
}
