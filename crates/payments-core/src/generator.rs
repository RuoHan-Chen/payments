use crate::ledger::{Decision, Reason};
use crate::scenario::{Scenario, Workload};
use crate::trace::{derive_signing_keys, sign_payment, Payment};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use std::collections::HashSet;

const PPM_DENOMINATOR: u32 = 1_000_000;
const PAIR_STREAM_CONST: u64 = 0xc2b2_ae3d_27d4_eb4f;

/// Draws the fixed distinct payer-payee pairs from a stream independent of the payment stream.
fn fixed_pairs(scenario: &Scenario) -> Vec<(u32, u32)> {
    let Workload::RepeatedPairs { pairs } = &scenario.workload else {
        return Vec::new();
    };
    let mut rng = ChaCha8Rng::seed_from_u64(scenario.seed ^ PAIR_STREAM_CONST);
    let mut seen = HashSet::with_capacity(*pairs as usize);
    let mut chosen = Vec::with_capacity(*pairs as usize);
    while chosen.len() < *pairs as usize {
        let payer = rng.gen_range(0..scenario.accounts);
        let mut payee = rng.gen_range(0..scenario.accounts - 1);
        if payee >= payer {
            payee += 1;
        }
        if seen.insert((payer, payee)) {
            chosen.push((payer, payee));
        }
    }
    chosen
}

pub struct TraceGenerator {
    scenario: Scenario,
    rng: ChaCha8Rng,
    signing_keys: Vec<ed25519_dalek::SigningKey>,
    pairs: Vec<(u32, u32)>,
    shadow_balances: Vec<u64>,
    next_seq: Vec<u64>,
    last_accepted: Option<Payment>,
    next_id: u64,
    position: u64,
    rejection_cursor: u8,
    #[cfg(test)]
    intended_outcomes: Vec<Decision>,
}

impl TraceGenerator {
    pub fn new(scenario: &Scenario) -> Self {
        scenario
            .validate()
            .expect("scenario must be valid before generating a trace");
        Self {
            scenario: scenario.clone(),
            rng: ChaCha8Rng::seed_from_u64(scenario.seed),
            signing_keys: derive_signing_keys(scenario),
            pairs: fixed_pairs(scenario),
            shadow_balances: vec![scenario.initial_balance; scenario.accounts as usize],
            next_seq: vec![0; scenario.accounts as usize],
            last_accepted: None,
            next_id: 0,
            position: 0,
            rejection_cursor: 0,
            #[cfg(test)]
            intended_outcomes: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn intended_outcomes(&self) -> &[Decision] {
        &self.intended_outcomes
    }

    fn next_fresh_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("payment count is bounded below u64::MAX");
        id
    }

    fn choose_pair(&mut self) -> (u32, u32) {
        match &self.scenario.workload {
            Workload::Uniform => {
                let payer = self.rng.gen_range(0..self.scenario.accounts);
                let mut payee = self.rng.gen_range(0..self.scenario.accounts - 1);
                if payee >= payer {
                    payee += 1;
                }
                (payer, payee)
            }
            Workload::RepeatedPairs { .. } => {
                let index = self.rng.gen_range(0..self.pairs.len());
                self.pairs[index]
            }
            Workload::HotRecipient {
                recipients,
                hot_share_ppm,
            } => {
                let (recipients, hot_share_ppm) = (*recipients, *hot_share_ppm);
                let hot = self.rng.gen_range(0..PPM_DENOMINATOR) < hot_share_ppm;
                let payee = self.rng.gen_range(
                    0..if hot {
                        recipients
                    } else {
                        self.scenario.accounts
                    },
                );
                // The payer is any account but the payee, so a hot payee stays hot.
                let mut payer = self.rng.gen_range(0..self.scenario.accounts - 1);
                if payer >= payee {
                    payer += 1;
                }
                (payer, payee)
            }
        }
    }

    fn choose_valid_amount(&mut self) -> u64 {
        self.rng
            .gen_range(self.scenario.amount_min..=self.scenario.amount_max)
    }

    fn valid_payment(&mut self) -> (Payment, Decision) {
        let (payer, payee) = self.choose_pair();
        let amount = self.choose_valid_amount();
        let seq = self.next_seq[payer as usize];
        let id = self.next_fresh_id();
        let payment = sign_payment(
            id,
            payer,
            payee,
            amount,
            seq,
            &self.signing_keys[payer as usize],
        );
        let decision = self.apply_shadow(&payment);
        (payment, decision)
    }

    fn injected_duplicate(&mut self) -> (Payment, Decision) {
        match self.last_accepted.clone() {
            Some(payment) => (payment, Decision::Rejected(Reason::Duplicate)),
            None => self.valid_payment(),
        }
    }

    fn injected_out_of_order(&mut self) -> (Payment, Decision) {
        let (payer, payee) = self.choose_pair();
        let skipped = self.rng.gen_range(0..=3_u64);
        let Some(seq) = self.next_seq[payer as usize]
            .checked_add(1)
            .and_then(|seq| seq.checked_add(skipped))
        else {
            return self.valid_payment();
        };
        let amount = self.choose_valid_amount();
        let id = self.next_fresh_id();
        let payment = sign_payment(
            id,
            payer,
            payee,
            amount,
            seq,
            &self.signing_keys[payer as usize],
        );
        let decision = self.apply_shadow(&payment);
        debug_assert_eq!(decision, Decision::Rejected(Reason::OutOfOrder));
        (payment, decision)
    }

    fn injected_insufficient_funds(&mut self) -> (Payment, Decision) {
        let (payer, payee) = self.choose_pair();
        let Some(amount) = self.shadow_balances[payer as usize].checked_add(1) else {
            return self.valid_payment();
        };
        let seq = self.next_seq[payer as usize];
        let id = self.next_fresh_id();
        let payment = sign_payment(
            id,
            payer,
            payee,
            amount,
            seq,
            &self.signing_keys[payer as usize],
        );
        let decision = self.apply_shadow(&payment);
        debug_assert_eq!(decision, Decision::Rejected(Reason::InsufficientFunds));
        (payment, decision)
    }

    fn apply_shadow(&mut self, payment: &Payment) -> Decision {
        let payer = payment.payer as usize;
        let payee = payment.payee as usize;
        if payer >= self.shadow_balances.len()
            || payee >= self.shadow_balances.len()
            || payer == payee
            || payment.amount == 0
        {
            return Decision::Rejected(Reason::Malformed);
        }
        if payment.seq != self.next_seq[payer] {
            return Decision::Rejected(Reason::OutOfOrder);
        }
        let payer_balance = self.shadow_balances[payer];
        let Some(payer_balance_after) = payer_balance.checked_sub(payment.amount) else {
            return Decision::Rejected(Reason::InsufficientFunds);
        };
        let Some(payee_balance) = self.shadow_balances[payee].checked_add(payment.amount) else {
            return Decision::Rejected(Reason::Malformed);
        };
        let Some(next_seq) = self.next_seq[payer].checked_add(1) else {
            return Decision::Rejected(Reason::Malformed);
        };
        self.shadow_balances[payer] = payer_balance_after;
        self.shadow_balances[payee] = payee_balance;
        self.next_seq[payer] = next_seq;
        self.last_accepted = Some(payment.clone());
        Decision::Accepted
    }

    fn injected_payment(&mut self) -> (Payment, Decision) {
        let kind = self.rejection_cursor;
        self.rejection_cursor = (self.rejection_cursor + 1) % 3;
        match kind {
            0 => self.injected_duplicate(),
            1 => self.injected_out_of_order(),
            _ => self.injected_insufficient_funds(),
        }
    }
}

impl Iterator for TraceGenerator {
    type Item = Payment;

    fn next(&mut self) -> Option<Self::Item> {
        if self.position >= self.scenario.payments {
            return None;
        }
        let (payment, decision) =
            if self.rng.gen_range(0..PPM_DENOMINATOR) < self.scenario.rejection_ppm {
                self.injected_payment()
            } else {
                self.valid_payment()
            };
        self.position += 1;
        #[cfg(test)]
        self.intended_outcomes.push(decision);
        #[cfg(not(test))]
        let _ = decision;
        Some(payment)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = (self.scenario.payments - self.position) as usize;
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for TraceGenerator {}
