use crate::{Error, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

pub const REQUIRED: &str = "payment-required";
pub const SIGNATURE: &str = "payment-signature";
pub const RESPONSE: &str = "payment-response";
pub const NETWORK: &str = "hedera:testnet";
pub const SCHEME: &str = "batch-settlement";
pub const BINDING: &str = "bajillion-v1";
const MAX_HEADER: usize = 8_192;
pub const MAX_REQUEST: usize = 1_024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Requirements {
    pub scheme: String,
    pub network: String,
    pub asset: String,
    pub amount: String,
    pub pay_to: String,
    pub max_timeout_seconds: u64,
    pub extra: QuoteDetails,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteDetails {
    pub binding: String,
    pub quote_id: String,
    pub epoch: u64,
    pub expires_at: u64,
    pub publisher_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub url: String,
    pub mime_type: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    pub x402_version: u8,
    pub resource: Resource,
    pub accepts: Vec<Requirements>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Authorization {
    pub x402_version: u8,
    pub accepted: Requirements,
    pub payload: Payload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Payload {
    pub quote_id: String,
    pub idempotency_key: String,
    pub agent_id: String,
    pub request_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentResponse {
    pub success: bool,
    pub commitment_id: String,
    pub transaction: String,
    pub network: String,
    pub extra: ReceiptDetails,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptDetails {
    pub binding: String,
    pub epoch: u64,
    pub receipt_b64: String,
    pub acknowledgement_b64: String,
    pub cumulative_amount: String,
}

pub fn encode<T: Serialize>(message: &T) -> Result<String> {
    Ok(STANDARD.encode(serde_json::to_vec(message)?))
}

pub fn decode<T: DeserializeOwned>(value: &str) -> Result<T> {
    let bytes = unbase64(value, MAX_HEADER * 3 / 4)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid("bad x402 JSON"))
}

pub fn base64(bytes: impl AsRef<[u8]>) -> String {
    STANDARD.encode(bytes)
}

pub fn unbase64(value: &str, limit: usize) -> Result<Vec<u8>> {
    if value.len() > limit.div_ceil(3) * 4 {
        return Err(Error::Invalid("encoded payload too large"));
    }
    let bytes = STANDARD
        .decode(value)
        .map_err(|_| Error::Invalid("bad base64"))?;
    if bytes.len() > limit {
        return Err(Error::Invalid("decoded payload too large"));
    }
    Ok(bytes)
}
