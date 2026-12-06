pub mod audit;
pub mod challenge;
pub mod committee;
pub mod coordinator;
mod crawl_limits;
pub mod da;
pub mod http;
pub mod journal;
pub mod merkle;
pub mod proxy;
pub mod registry;
pub mod settlement;
pub mod validator;
pub mod x402;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type Address = [u8; 20];
pub type Hash = [u8; 32];
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid request: {0}")]
    Invalid(&'static str),
    #[error("unknown {0}")]
    NotFound(&'static str),
    #[error("conflict: {0}")]
    Conflict(&'static str),
    #[error("{reason}")]
    RateLimited {
        reason: &'static str,
        retry_after: u64,
    },
    #[error("settlement: {0}")]
    Settlement(String),
    #[error("journal I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Payout {
    pub publisher: Address,
    pub amount_tinybars: u64,
    pub proof: Vec<Hash>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub epoch: u64,
    pub matrix_root: Hash,
    pub claim_root: Hash,
    #[serde(with = "decimal_u128")]
    pub total_payout: u128,
    pub active_pairs: usize,
    pub payouts: Vec<Payout>,
    #[serde(default)]
    pub payer_debits: Vec<(Address, u64)>,
    #[serde(default)]
    pub withdrawals: Vec<(Address, u64)>,
}

mod decimal_u128 {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u128, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

pub fn display_hex(bytes: &[u8]) -> String {
    format!("0x{}", hex::encode(bytes))
}

pub fn parse_hex<const N: usize>(value: &str) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    hex::decode_to_slice(value.strip_prefix("0x").unwrap_or(value), &mut bytes)
        .map_err(|_| Error::Invalid("invalid hex value or length"))?;
    Ok(bytes)
}
