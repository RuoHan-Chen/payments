use crate::ledger::{Decision, Reason};
use crate::scenario::Scenario;
use crate::trace::{verifying_keys, Payment};
use ed25519_dalek::{Signature, VerifyingKey};
use rayon::prelude::*;
use std::collections::HashSet;

/// Admission state shared by the strategies: the same base checks, in the same order, for each.
pub struct Admission {
    initial_balance: u64,
    pub(super) balances: Vec<u64>,
    next_seq: Vec<u64>,
    seen_ids: HashSet<u64>,
    keys: Vec<VerifyingKey>,
    workers: u32,
    pool: Option<rayon::ThreadPool>,
}

impl Admission {
    pub fn new(scenario: &Scenario) -> Self {
        scenario
            .validate()
            .expect("scenario must be valid before creating a strategy");
        let accounts = scenario.accounts as usize;
        Self {
            initial_balance: scenario.initial_balance,
            balances: vec![scenario.initial_balance; accounts],
            next_seq: vec![0; accounts],
            seen_ids: HashSet::new(),
            keys: verifying_keys(scenario),
            workers: 1,
            pool: None,
        }
    }

    /// Configures the worker pool for parallel strict signature verification.
    pub fn set_workers(&mut self, workers: u32) {
        let workers = workers.max(1);
        if workers == self.workers {
            return;
        }
        self.workers = workers;
        self.pool = if workers > 1 {
            Some(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(workers as usize)
                    .build()
                    .expect("worker thread pool"),
            )
        } else {
            None
        };
    }

    fn verify_one(&self, payment: &Payment) -> bool {
        let signature = Signature::from_bytes(&payment.signature);
        self.keys.get(payment.payer as usize).is_some_and(|key| {
            key.verify_strict(&payment.signing_message(), &signature)
                .is_ok()
        })
    }

    /// Checks each payment's payer signature individually with `verify_strict`, in parallel when
    /// more than one worker is configured. Preserves exact `verify_strict` semantics.
    pub(super) fn verify_strict_chunk(&self, payments: &[Payment]) -> Vec<bool> {
        match &self.pool {
            Some(pool) if payments.len() > 1 => pool.install(|| {
                payments
                    .par_iter()
                    .map(|payment| self.verify_one(payment))
                    .collect()
            }),
            _ => payments
                .iter()
                .map(|payment| self.verify_one(payment))
                .collect(),
        }
    }

    /// Checks one payment and, when accepted, moves the amount so later payments can spend it.
    pub(super) fn admit(&mut self, payment: &Payment) -> Decision {
        let signature = Signature::from_bytes(&payment.signature);
        let key = self.keys.get(payment.payer as usize).copied();
        self.admit_with(payment, || {
            key.is_some_and(|key| {
                key.verify_strict(&payment.signing_message(), &signature)
                    .is_ok()
            })
        })
    }

    /// Checks the payer signature of each payment, as a group. Entry `i` is false when payment
    /// `i` names an unknown payer or its signature is invalid.
    ///
    /// The group is first checked with ed25519 batch verification. If that fails, every
    /// signature is checked on its own with `verify_strict`, so one bad signature costs one
    /// extra pass and cannot reject its neighbours.
    pub fn verify_many(&self, payments: &[Payment]) -> Vec<bool> {
        let mut known = Vec::with_capacity(payments.len());
        let mut messages = Vec::with_capacity(payments.len());
        let mut signatures = Vec::with_capacity(payments.len());
        let mut keys = Vec::with_capacity(payments.len());
        for (index, payment) in payments.iter().enumerate() {
            if let Some(key) = self.keys.get(payment.payer as usize) {
                known.push(index);
                messages.push(payment.signing_message());
                signatures.push(Signature::from_bytes(&payment.signature));
                keys.push(*key);
            }
        }
        let mut verified = vec![false; payments.len()];
        let message_refs: Vec<&[u8]> = messages.iter().map(|message| message.as_ref()).collect();
        if ed25519_dalek::verify_batch(&message_refs, &signatures, &keys).is_ok() {
            for index in known {
                verified[index] = true;
            }
        } else {
            for (position, index) in known.into_iter().enumerate() {
                verified[index] = keys[position]
                    .verify_strict(message_refs[position], &signatures[position])
                    .is_ok();
            }
        }
        verified
    }

    /// Like the strategies' admission, but the caller supplies the payer-authorization check.
    /// `authorized` runs at the position of the signature check and only for in-range accounts.
    pub fn admit_with(&mut self, payment: &Payment, authorized: impl FnOnce() -> bool) -> Decision {
        if !self.seen_ids.insert(payment.id) {
            return Decision::Rejected(Reason::Duplicate);
        }
        let payer = payment.payer as usize;
        let payee = payment.payee as usize;
        if payer >= self.balances.len() || payee >= self.balances.len() {
            return Decision::Rejected(Reason::Malformed);
        }
        if !authorized() {
            return Decision::Rejected(Reason::InvalidSignature);
        }
        if payer == payee || payment.amount == 0 {
            return Decision::Rejected(Reason::Malformed);
        }
        if payment.seq != self.next_seq[payer] {
            return Decision::Rejected(Reason::OutOfOrder);
        }
        let Some(debited) = self.balances[payer].checked_sub(payment.amount) else {
            return Decision::Rejected(Reason::InsufficientFunds);
        };
        let Some(credited) = self.balances[payee].checked_add(payment.amount) else {
            return Decision::Rejected(Reason::Malformed);
        };
        let Some(next_seq) = self.next_seq[payer].checked_add(1) else {
            return Decision::Rejected(Reason::Malformed);
        };
        self.balances[payer] = debited;
        self.balances[payee] = credited;
        self.next_seq[payer] = next_seq;
        Decision::Accepted
    }

    /// Balances after every admitted payment.
    pub fn balances(&self) -> &[u64] {
        &self.balances
    }

    pub fn reset(&mut self) {
        self.balances.fill(self.initial_balance);
        self.next_seq.fill(0);
        self.seen_ids.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generator::TraceGenerator;
    use crate::strategy;

    fn scenario() -> Scenario {
        let mut scenario = Scenario::new(11, 300);
        scenario.accounts = 20;
        scenario
    }

    #[test]
    fn a_forged_signature_fails_alone_in_a_verified_group() {
        let scenario = scenario();
        let mut payments: Vec<Payment> = TraceGenerator::new(&scenario).take(40).collect();
        payments[7].signature[3] ^= 1;
        payments[21].payer = scenario.accounts;
        let verified = Admission::new(&scenario).verify_many(&payments);
        for (index, verified) in verified.iter().enumerate() {
            assert_eq!(*verified, index != 7 && index != 21, "payment {index}");
        }
    }

    #[test]
    fn grouped_verification_gives_the_decisions_of_per_payment_submission() {
        let scenario = scenario();
        let mut payments: Vec<Payment> = TraceGenerator::new(&scenario).collect();
        payments[5].signature[0] ^= 1;
        for (mut single, mut grouped) in strategy::all(&scenario)
            .into_iter()
            .zip(strategy::all(&scenario))
        {
            for group in payments.chunks(16) {
                let verified = grouped.verify_many(group).unwrap();
                for (payment, verified) in group.iter().zip(verified) {
                    assert_eq!(
                        grouped.submit_verified(payment, verified),
                        single.submit(payment),
                        "{}",
                        single.name()
                    );
                }
            }
            assert_eq!(grouped.admitted_balances(), single.admitted_balances());
        }
    }

    /// Known limit of the grouped path: a payer who adds a low-order point to `R` gets a
    /// signature that `verify_strict` always rejects but batch verification accepts about half
    /// the time. Grouped verification is therefore not decision-equivalent on adversarial input.
    #[test]
    fn grouped_verification_can_accept_a_signature_the_per_payment_path_rejects() {
        use curve25519_dalek::constants::{ED25519_BASEPOINT_POINT, EIGHT_TORSION};
        use curve25519_dalek::scalar::Scalar;
        use sha2::{Digest, Sha512};

        let scenario = scenario();
        let mut payment = TraceGenerator::new(&scenario).next().unwrap();
        let key = &crate::trace::derive_signing_keys(&scenario)[payment.payer as usize];
        let message = payment.signing_message();
        let nonce = Scalar::from(7u64);
        let commitment = (ED25519_BASEPOINT_POINT * nonce + EIGHT_TORSION[4]).compress();
        let challenge = Scalar::from_hash(
            Sha512::new()
                .chain_update(commitment.as_bytes())
                .chain_update(key.verifying_key().as_bytes())
                .chain_update(message),
        );
        let response = nonce + challenge * key.to_scalar();
        payment.signature[..32].copy_from_slice(commitment.as_bytes());
        payment.signature[32..].copy_from_slice(response.as_bytes());

        let mut single = Admission::new(&scenario);
        assert_eq!(
            single.admit(&payment),
            Decision::Rejected(Reason::InvalidSignature)
        );
        let grouped = Admission::new(&scenario);
        let accepted = (0..64).any(|_| grouped.verify_many(std::slice::from_ref(&payment))[0]);
        assert!(accepted, "batch verification never accepted the signature");
    }

    #[test]
    fn parallel_strict_verification_matches_single_worker() {
        let scenario = scenario();
        let mut payments: Vec<Payment> = TraceGenerator::new(&scenario).collect();
        payments[5].signature[0] ^= 1;
        for (mut single, mut parallel) in strategy::all(&scenario)
            .into_iter()
            .zip(strategy::all(&scenario))
        {
            parallel.set_workers(4);
            for chunk in payments.chunks(4) {
                let got = parallel.submit_chunk(chunk);
                let expected: Vec<Decision> = chunk.iter().map(|p| single.submit(p)).collect();
                assert_eq!(got, expected, "{}", single.name());
            }
            assert_eq!(parallel.admitted_balances(), single.admitted_balances());
        }
    }
}
