use crate::{Address, Error, Result};
use commonware_codec::{Decode, Encode};
use commonware_cryptography::ed25519::PublicKey;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub name: String,
    pub public_key: [u8; 32],
    #[serde(default)]
    pub payer_address: Address,
    pub budget_tinybars: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Publisher {
    pub name: String,
    pub domain: String,
    pub price_tinybars: u64,
    pub public_key: [u8; 32],
    pub payout: Address,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    pub agents: BTreeMap<String, Agent>,
    pub publishers: BTreeMap<String, Publisher>,
}

pub fn key(bytes: &[u8; 32]) -> Result<PublicKey> {
    PublicKey::decode_cfg(commonware_codec::Copying(bytes), &())
        .map_err(|_| Error::Invalid("bad Ed25519 public key"))
}

pub fn key_bytes(key: &PublicKey) -> [u8; 32] {
    key.encode()
        .as_ref()
        .try_into()
        .expect("Ed25519 public key is 32 bytes")
}

impl Registry {
    pub fn validate(&self) -> Result<()> {
        let mut keys = BTreeSet::new();
        let mut payers = BTreeSet::new();
        for agent in self.agents.values() {
            key(&agent.public_key)?;
            if !keys.insert(agent.public_key) {
                return Err(Error::Invalid("duplicate identity key"));
            }
            if agent.payer_address == [0; 20] || !payers.insert(agent.payer_address) {
                return Err(Error::Invalid("invalid or duplicate payer address"));
            }
        }
        for publisher in self.publishers.values() {
            key(&publisher.public_key)?;
            if !keys.insert(publisher.public_key)
                || publisher.price_tinybars == 0
                || publisher.payout == [0; 20]
            {
                return Err(Error::Invalid("invalid publisher key, price or payout"));
            }
        }
        Ok(())
    }
}
