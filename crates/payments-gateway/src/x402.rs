use crate::{Error, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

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

pub(crate) fn seal_quote(key: &[u8; 32], page: &str, accepted: &mut Requirements) -> Result<()> {
    let nonce = hex::encode(rand::random::<[u8; 16]>());
    let tag = quote_tag(key, page, accepted, &nonce)?;
    accepted.extra.quote_id = format!("v1.{nonce}.{}", hex::encode(tag));
    Ok(())
}

pub(crate) fn verify_quote(
    key: &[u8; 32],
    page: &str,
    accepted: &Requirements,
    quote_id: &str,
    now: u64,
) -> Result<()> {
    if quote_id != accepted.extra.quote_id || accepted.extra.expires_at <= now {
        return Err(Error::Invalid("quote ID mismatch or expired quote"));
    }
    let (nonce, tag) = quote_id
        .strip_prefix("v1.")
        .and_then(|token| token.split_once('.'))
        .filter(|(nonce, tag)| {
            nonce.len() == 32
                && nonce
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && tag.len() == 64
        })
        .ok_or(Error::Invalid("invalid quote token"))?;
    let expected = hex::encode(quote_tag(key, page, accepted, nonce)?);
    if !bool::from(expected.as_bytes().ct_eq(tag.as_bytes())) {
        return Err(Error::Invalid("invalid quote token"));
    }
    Ok(())
}

fn quote_tag(key: &[u8; 32], page: &str, accepted: &Requirements, nonce: &str) -> Result<[u8; 32]> {
    let mut terms = accepted.clone();
    terms.extra.quote_id.clear();
    Ok(hmac_sha256(
        key,
        &serde_json::to_vec(&(nonce, page, terms))?,
    ))
}

fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut inner = [0x36; 64];
    let mut outer = [0x5c; 64];
    for ((i, o), k) in inner.iter_mut().zip(&mut outer).zip(key) {
        *i ^= k;
        *o ^= k;
    }
    let digest = Sha256::new()
        .chain_update(inner)
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(outer)
        .chain_update(digest)
        .finalize()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc_4231() {
        let mut key = [0; 32];
        key[..20].fill(0x0b);
        assert_eq!(
            hex::encode(hmac_sha256(&key, b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn a_valid_quote_expires_at_its_authenticated_deadline() {
        let key = [1; 32];
        let mut terms = Requirements {
            scheme: SCHEME.into(),
            network: NETWORK.into(),
            asset: "0.0.0".into(),
            amount: "10".into(),
            pay_to: "publisher-address".into(),
            max_timeout_seconds: 60,
            extra: QuoteDetails {
                binding: BINDING.into(),
                quote_id: String::new(),
                epoch: 1,
                expires_at: 100,
                publisher_id: "publisher".into(),
            },
        };
        seal_quote(&key, "/page", &mut terms).unwrap();
        let token = &terms.extra.quote_id;
        verify_quote(&key, "/page", &terms, token, 99).unwrap();
        assert!(matches!(
            verify_quote(&key, "/page", &terms, token, 100),
            Err(Error::Invalid("quote ID mismatch or expired quote"))
        ));
    }
}
