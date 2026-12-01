use crate::scenario::{Scenario, Workload};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};

pub const GENERATOR_VERSION: &str = "1";
const SIGNING_DOMAIN: &[u8] = b"payments-bench/v1";
const KEY_STREAM_CONST: u64 = 0x9e37_79b9_7f4a_7c15;
const SIGNED_MESSAGE_LENGTH: usize = SIGNING_DOMAIN.len() + 32;
const CANONICAL_RECORD_LENGTH: usize = 96;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payment {
    pub id: u64,
    pub payer: u32,
    pub payee: u32,
    pub amount: u64,
    pub seq: u64,
    pub signature: [u8; 64],
}

impl Payment {
    pub fn canonical_bytes(&self) -> [u8; CANONICAL_RECORD_LENGTH] {
        let mut bytes = [0; CANONICAL_RECORD_LENGTH];
        bytes[0..8].copy_from_slice(&self.id.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.payer.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.payee.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.amount.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.seq.to_le_bytes());
        bytes[32..].copy_from_slice(&self.signature);
        bytes
    }

    pub(crate) fn signing_message(&self) -> [u8; SIGNED_MESSAGE_LENGTH] {
        let mut message = [0; SIGNED_MESSAGE_LENGTH];
        message[..SIGNING_DOMAIN.len()].copy_from_slice(SIGNING_DOMAIN);
        let mut offset = SIGNING_DOMAIN.len();
        message[offset..offset + 8].copy_from_slice(&self.id.to_le_bytes());
        offset += 8;
        message[offset..offset + 4].copy_from_slice(&self.payer.to_le_bytes());
        offset += 4;
        message[offset..offset + 4].copy_from_slice(&self.payee.to_le_bytes());
        offset += 4;
        message[offset..offset + 8].copy_from_slice(&self.amount.to_le_bytes());
        offset += 8;
        message[offset..offset + 8].copy_from_slice(&self.seq.to_le_bytes());
        message
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceHeader {
    pub generator_version: String,
    pub seed: u64,
    pub accounts: u32,
    pub payments: u64,
    pub amount_min: u64,
    pub amount_max: u64,
    pub workload: Workload,
    pub rejection_ppm: u32,
    pub initial_balance: u64,
}

impl TraceHeader {
    pub fn from_scenario(scenario: &Scenario) -> Self {
        Self {
            generator_version: GENERATOR_VERSION.to_string(),
            seed: scenario.seed,
            accounts: scenario.accounts,
            payments: scenario.payments,
            amount_min: scenario.amount_min,
            amount_max: scenario.amount_max,
            workload: scenario.workload.clone(),
            rejection_ppm: scenario.rejection_ppm,
            initial_balance: scenario.initial_balance,
        }
    }
}

pub fn verifying_keys(scenario: &Scenario) -> Vec<VerifyingKey> {
    derive_signing_keys(scenario)
        .iter()
        .map(SigningKey::verifying_key)
        .collect()
}

pub(crate) fn derive_signing_keys(scenario: &Scenario) -> Vec<SigningKey> {
    scenario
        .validate()
        .expect("scenario must be valid before deriving keys");
    let mut rng = ChaCha8Rng::seed_from_u64(scenario.seed ^ KEY_STREAM_CONST);
    (0..scenario.accounts)
        .map(|_| SigningKey::generate(&mut rng))
        .collect()
}

pub(crate) fn sign_payment(
    id: u64,
    payer: u32,
    payee: u32,
    amount: u64,
    seq: u64,
    signing_key: &SigningKey,
) -> Payment {
    let mut payment = Payment {
        id,
        payer,
        payee,
        amount,
        seq,
        signature: [0; 64],
    };
    payment.signature = signing_key.sign(&payment.signing_message()).to_bytes();
    payment
}
