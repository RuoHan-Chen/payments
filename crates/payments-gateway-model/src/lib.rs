//! A local model of the mechanism Circle publishes for Gateway Nanopayments. It is not Circle
//! Gateway, calls no Circle service and says nothing about Circle's performance.
//!
//! Modeled, from Circle's public description:
//! - each payment carries an EIP-3009 `TransferWithAuthorization` signed as EIP-712 typed data
//!   (secp256k1 ECDSA over keccak256, checked here with libsecp256k1);
//! - the service recovers the signer, checks the off-chain balance and deducts it at once;
//! - at settlement the batch of authorizations is verified again in an enclave, which signs one
//!   batch attestation; the verifier checks that one signature and updates balances.
//!
//! Assumed, because Circle does not publish it: the settlement payload is one balance change per
//! touched account plus a 65-byte attestation. The enclave is an ordinary in-process key, and
//! there is no chain, network, persistence or cross-chain liquidity.

#![forbid(unsafe_code)]

use payments_core::strategy::{Admission, ApplyError, Artifact, Strategy};
use payments_core::{Decision, Payment, Reason, Scenario};
use rand_chacha::rand_core::{RngCore, SeedableRng};
use rand_chacha::ChaCha8Rng;
use rayon::prelude::*;
use secp256k1::ecdsa::RecoverableSignature;
use secp256k1::{Message, PublicKey, SecretKey, SECP256K1};
use sha3::{Digest, Keccak256};
use std::collections::{BTreeMap, HashMap};

/// Bytes of the modeled batch attestation: r, s and the recovery byte.
pub const ATTESTATION_LENGTH: usize = 65;
/// Bytes of one modeled balance change: account and signed amount, as in net clearing.
pub const DELTA_LENGTH: usize = 20;

type Address = [u8; 20];
type Authorization = RecoverableSignature;

fn keccak(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Keccak256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

fn address(key: &PublicKey) -> Address {
    let hash = keccak(&[&key.serialize_uncompressed()[1..]]);
    hash[12..].try_into().expect("20 bytes")
}

fn word(value: u64) -> [u8; 32] {
    let mut word = [0; 32];
    word[24..].copy_from_slice(&value.to_be_bytes());
    word
}

fn address_word(address: &Address) -> [u8; 32] {
    let mut word = [0; 32];
    word[12..].copy_from_slice(address);
    word
}

fn sign(key: &SecretKey, digest: &[u8; 32]) -> Authorization {
    SECP256K1.sign_ecdsa_recoverable(&Message::from_digest(*digest), key)
}

fn recover(digest: &[u8; 32], authorization: &Authorization) -> Option<Address> {
    SECP256K1
        .recover_ecdsa(&Message::from_digest(*digest), authorization)
        .ok()
        .map(|key| address(&key))
}

fn secret(rng: &mut ChaCha8Rng) -> SecretKey {
    loop {
        let mut bytes = [0; 32];
        rng.fill_bytes(&mut bytes);
        if let Ok(key) = SecretKey::from_slice(&bytes) {
            return key;
        }
    }
}

/// Work counted since construction or the last reset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Signer recoveries on the payment path.
    pub authorizations_checked: u64,
    /// Signer recoveries repeated at settlement.
    pub authorizations_rechecked: u64,
    pub batches_attested: u64,
}

/// The signed authorizations and what is needed to check them.
struct Signed {
    domain: [u8; 32],
    type_hash: [u8; 32],
    addresses: Vec<Address>,
    authorizations: HashMap<u64, Authorization>,
}

impl Signed {
    /// EIP-712 digest of the payment as a `TransferWithAuthorization`. The payment id and
    /// sequence number form the nonce and the validity window is open.
    fn digest(&self, payment: &Payment) -> [u8; 32] {
        let mut nonce = [0; 32];
        nonce[..8].copy_from_slice(&payment.id.to_be_bytes());
        nonce[24..].copy_from_slice(&payment.seq.to_be_bytes());
        let message = keccak(&[
            &self.type_hash,
            &address_word(&self.addresses[payment.payer as usize]),
            &address_word(&self.addresses[payment.payee as usize]),
            &word(payment.amount),
            &word(0),
            &word(u64::MAX),
            &nonce,
        ]);
        keccak(&[&[0x19, 0x01], &self.domain, &message])
    }

    fn authorized(&self, payment: &Payment) -> bool {
        self.authorizations
            .get(&payment.id)
            .and_then(|authorization| recover(&self.digest(payment), authorization))
            .is_some_and(|signer| signer == self.addresses[payment.payer as usize])
    }
}

/// See the crate documentation. The name `gateway-model` marks every record as a model.
pub struct GatewayModel {
    admission: Admission,
    signed: Signed,
    enclave: SecretKey,
    enclave_address: Address,
    pending: Vec<Payment>,
    held: Vec<Payment>,
    settled: Vec<u64>,
    counters: Counters,
    workers: u32,
    pool: Option<rayon::ThreadPool>,
}

impl GatewayModel {
    /// Derives one secp256k1 key per account from the scenario seed and signs an authorization
    /// for every payment in `trace`. Where the reference decision is an invalid signature the
    /// authorization is signed by the wrong account, so the model has to find that out itself.
    pub fn new(scenario: &Scenario, trace: &[Payment], decisions: &[Decision]) -> Self {
        assert_eq!(trace.len(), decisions.len(), "one decision per payment");
        let admission = Admission::new(scenario);
        let settled = admission.balances().to_vec();
        let mut rng = ChaCha8Rng::seed_from_u64(scenario.seed ^ 0x0067_6174_6577_6179);
        let keys: Vec<SecretKey> = (0..scenario.accounts).map(|_| secret(&mut rng)).collect();
        let enclave = secret(&mut rng);
        let public = |key: &SecretKey| address(&PublicKey::from_secret_key(SECP256K1, key));
        let addresses: Vec<Address> = keys.iter().map(public).collect();
        let enclave_address = public(&enclave);
        let domain = keccak(&[
            &keccak(&[b"EIP712Domain(string name,string version,uint256 chainId)"]),
            &keccak(&[b"payments-gateway-model"]),
            &keccak(&[b"1"]),
            &word(0),
        ]);
        let type_hash = keccak(&[b"TransferWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)"]);
        let mut signed = Signed {
            domain,
            type_hash,
            addresses,
            authorizations: HashMap::with_capacity(trace.len()),
        };
        let accounts = keys.len();
        for (payment, decision) in trace.iter().zip(decisions) {
            if payment.payer as usize >= accounts || payment.payee as usize >= accounts {
                continue;
            }
            let forged = *decision == Decision::Rejected(Reason::InvalidSignature);
            let signer = (payment.payer as usize + usize::from(forged)) % accounts;
            let authorization = sign(&keys[signer], &signed.digest(payment));
            // The first occurrence of an id is the one admission can accept.
            signed
                .authorizations
                .entry(payment.id)
                .or_insert(authorization);
        }
        Self {
            admission,
            signed,
            enclave,
            enclave_address,
            pending: Vec::new(),
            held: Vec::new(),
            settled,
            counters: Counters::default(),
            workers: 1,
            pool: None,
        }
    }

    fn batch_digest(deltas: &BTreeMap<u32, i128>) -> [u8; 32] {
        let mut hasher = Keccak256::new();
        for (account, delta) in deltas {
            hasher.update(account.to_be_bytes());
            hasher.update(delta.to_be_bytes());
        }
        hasher.finalize().into()
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }
}

impl Strategy for GatewayModel {
    fn name(&self) -> &'static str {
        "gateway-model"
    }

    fn submit(&mut self, payment: &Payment) -> Decision {
        let signed = &self.signed;
        let mut checked = false;
        let decision = self.admission.admit_with(payment, || {
            checked = true;
            signed.authorized(payment)
        });
        self.counters.authorizations_checked += u64::from(checked);
        if decision == Decision::Accepted {
            self.pending.push(payment.clone());
        }
        decision
    }

    fn set_workers(&mut self, workers: u32) {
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

    fn submit_chunk(&mut self, payments: &[Payment]) -> Vec<Decision> {
        let Some(pool) = self.pool.as_ref() else {
            return payments
                .iter()
                .map(|payment| self.submit(payment))
                .collect();
        };
        if payments.len() <= 1 {
            return payments
                .iter()
                .map(|payment| self.submit(payment))
                .collect();
        }
        let signed = &self.signed;
        let accounts = signed.addresses.len();
        let authorized: Vec<bool> = pool.install(|| {
            payments
                .par_iter()
                .map(|payment| {
                    (payment.payer as usize) < accounts
                        && (payment.payee as usize) < accounts
                        && signed.authorized(payment)
                })
                .collect()
        });
        let mut decisions = Vec::with_capacity(payments.len());
        for (payment, ok) in payments.iter().zip(authorized) {
            let mut checked = false;
            let decision = self.admission.admit_with(payment, || {
                checked = true;
                ok
            });
            self.counters.authorizations_checked += u64::from(checked);
            if decision == Decision::Accepted {
                self.pending.push(payment.clone());
            }
            decisions.push(decision);
        }
        decisions
    }

    fn pending(&self) -> usize {
        self.pending.len()
    }

    fn close(&mut self) -> Option<Artifact> {
        if self.pending.is_empty() {
            return None;
        }
        self.held = std::mem::take(&mut self.pending);
        let mut accounts: Vec<u32> = self.held.iter().flat_map(|p| [p.payer, p.payee]).collect();
        accounts.sort_unstable();
        accounts.dedup();
        Some(Artifact::Held {
            entries: accounts.len(),
            encoded_len: accounts.len() * DELTA_LENGTH + ATTESTATION_LENGTH,
        })
    }

    fn apply(&mut self, artifact: &Artifact) -> Result<(), ApplyError> {
        if !matches!(artifact, Artifact::Held { .. }) || self.held.is_empty() {
            return Err(ApplyError::WrongArtifact);
        }
        // Enclave: check every authorization again and net the batch.
        if let Some(pool) = self.pool.as_ref() {
            let signed = &self.signed;
            let all_ok = pool.install(|| {
                self.held
                    .par_iter()
                    .all(|payment| signed.authorized(payment))
            });
            if !all_ok {
                return Err(ApplyError::Malformed);
            }
        } else {
            for payment in &self.held {
                if !self.signed.authorized(payment) {
                    return Err(ApplyError::Malformed);
                }
            }
        }
        let mut deltas: BTreeMap<u32, i128> = BTreeMap::new();
        for payment in &self.held {
            let amount = i128::from(payment.amount);
            *deltas.entry(payment.payer).or_insert(0) -= amount;
            *deltas.entry(payment.payee).or_insert(0) += amount;
        }
        self.counters.authorizations_rechecked += self.held.len() as u64;
        let digest = Self::batch_digest(&deltas);
        let attestation = sign(&self.enclave, &digest);
        // Verifier: one signature check, then the balance changes, all or nothing.
        if recover(&digest, &attestation) != Some(self.enclave_address) {
            return Err(ApplyError::Malformed);
        }
        let mut updated = Vec::with_capacity(deltas.len());
        for (&account, &delta) in &deltas {
            let balance = *self
                .settled
                .get(account as usize)
                .ok_or(ApplyError::UnknownAccount(account))?;
            let next = i128::from(balance) + delta;
            if next < 0 {
                return Err(ApplyError::Overdraft(account));
            }
            let next = u64::try_from(next).map_err(|_| ApplyError::Overflow(account))?;
            updated.push((account as usize, next));
        }
        for (account, balance) in updated {
            self.settled[account] = balance;
        }
        self.counters.batches_attested += 1;
        self.held.clear();
        Ok(())
    }

    fn admitted_balances(&self) -> &[u64] {
        self.admission.balances()
    }

    fn settled_balances(&self) -> &[u64] {
        &self.settled
    }

    fn reset(&mut self) {
        self.admission.reset();
        self.settled.copy_from_slice(self.admission.balances());
        self.pending.clear();
        self.held.clear();
        self.counters = Counters::default();
    }
}

#[cfg(test)]
mod tests;
