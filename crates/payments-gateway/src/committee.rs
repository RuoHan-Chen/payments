use crate::{
    display_hex,
    merkle::keccak,
    settlement::{address_word, wide, word, NetworkInfo},
    Address, Error, Hash, Manifest, Result,
};
use secp256k1::{Message, PublicKey, Secp256k1, SecretKey};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, thread};

const THRESHOLD: usize = 2;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CommitteeAttestation {
    pub threshold: usize,
    pub total_validators: usize,
    pub signers: Vec<String>,
    pub verifier_proof_hex: String,
}

pub struct ValidatorCommittee {
    keys: [SecretKey; 3],
    addresses: [Address; 3],
}

impl ValidatorCommittee {
    pub fn new(keys: [[u8; 32]; 3]) -> Result<Self> {
        let secp = Secp256k1::new();
        let [a, b, c] = keys.map(|key| {
            SecretKey::from_slice(&key).map_err(|_| Error::Invalid("invalid ECDSA validator key"))
        });
        let keys = [a?, b?, c?];
        let addresses = keys.map(|key| {
            let public = PublicKey::from_secret_key(&secp, &key).serialize_uncompressed();
            keccak(&public[1..])[12..].try_into().unwrap()
        });
        if addresses.iter().collect::<BTreeSet<_>>().len() != addresses.len()
            || addresses.contains(&[0; 20])
        {
            return Err(Error::Invalid("validator keys must be distinct"));
        }
        Ok(Self { keys, addresses })
    }

    pub fn addresses(&self) -> [String; 3] {
        self.addresses.map(|address| display_hex(&address))
    }

    pub(crate) fn accepts_attestation(&self, attestation: &CommitteeAttestation) -> bool {
        let addresses = self.addresses();
        let signers: BTreeSet<_> = attestation.signers.iter().collect();
        signers.len() >= THRESHOLD
            && signers.len() == attestation.signers.len()
            && signers.into_iter().all(|signer| addresses.contains(signer))
    }

    pub fn attest_close(
        &self,
        network: &NetworkInfo,
        manifest: &Manifest,
        validate: impl Fn() -> Result<Manifest> + Sync,
    ) -> Result<CommitteeAttestation> {
        let digest = close_digest(network, manifest);
        let results = thread::scope(|scope| {
            self.keys
                .iter()
                .zip(self.addresses)
                .map(|(key, address)| {
                    let validate = &validate;
                    scope.spawn(move || {
                        if validate().ok().as_ref() != Some(manifest) {
                            return None;
                        }
                        Some((display_hex(&address), sign(digest, key)))
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(|worker| worker.join().ok().flatten())
                .collect::<Vec<_>>()
        });
        if results.len() < THRESHOLD {
            return Err(Error::Conflict("committee could not validate the close"));
        }
        let (signers, signatures): (Vec<_>, Vec<_>) = results.into_iter().unzip();
        Ok(CommitteeAttestation {
            threshold: THRESHOLD,
            total_validators: self.keys.len(),
            signers,
            verifier_proof_hex: display_hex(&encode_signatures(&signatures)),
        })
    }
}

fn close_digest(network: &NetworkInfo, manifest: &Manifest) -> Hash {
    let words = [
        word(network.chain_id),
        address_word(network.escrow),
        word(manifest.epoch),
        manifest.claim_root,
        manifest.matrix_root,
        wide(manifest.total_payout),
    ];
    let payload = keccak(&words.concat());
    keccak(&[b"\x19Ethereum Signed Message:\n32".as_slice(), &payload].concat())
}

fn sign(digest: Hash, key: &SecretKey) -> [u8; 65] {
    let (recovery, compact) = Secp256k1::new()
        .sign_ecdsa_recoverable(&Message::from_digest(digest), key)
        .serialize_compact();
    let mut signature = [0; 65];
    signature[..64].copy_from_slice(&compact);
    signature[64] = 27 + recovery.to_i32() as u8;
    signature
}

fn encode_signatures(signatures: &[[u8; 65]]) -> Vec<u8> {
    let count = signatures.len() as u64;
    let mut encoded = [word(32), word(count)].concat();
    for i in 0..count {
        encoded.extend(word(32 * count + 128 * i));
    }
    for signature in signatures {
        encoded.extend(word(65));
        encoded.extend(signature);
        encoded.extend([0; 31]);
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_foundry_committee_vector() {
        let network = NetworkInfo::new(
            296,
            crate::parse_hex("0000000000000000000000000000000000001234").unwrap(),
        );
        let manifest = Manifest {
            epoch: 1,
            claim_root: word(2),
            matrix_root: word(3),
            total_payout: 400,
            payouts: vec![],
            active_pairs: 0,
        };
        let digest = close_digest(&network, &manifest);
        assert_eq!(
            hex::encode(digest),
            "e6a6206bdc482ab48e258948a8c032f51d8d6b8237d1bfbac21415183da77979"
        );
        let signatures =
            [1, 2].map(|key| sign(digest, &SecretKey::from_slice(&word(key)).unwrap()));
        assert_eq!(
            hex::encode(encode_signatures(&signatures)),
            concat!(
                "0000000000000000000000000000000000000000000000000000000000000020",
                "0000000000000000000000000000000000000000000000000000000000000002",
                "0000000000000000000000000000000000000000000000000000000000000040",
                "00000000000000000000000000000000000000000000000000000000000000c0",
                "0000000000000000000000000000000000000000000000000000000000000041",
                "fa70b4b19afd2743626d1c5e057f3845557cd0ac6f21b547241cccc53e7f39614",
                "07bb98e426049a999eff025ad72277886b8fbc246aca21efee8bb6ce2ddf77a",
                "1b00000000000000000000000000000000000000000000000000000000000000",
                "0000000000000000000000000000000000000000000000000000000000000041",
                "4170e083360c9cd9bfee8081aa983f04e0c392400e2db91ef3c49cdf2d4aa7e95",
                "eb4103f1b1e0dbcf55514239bb274334e0466b5650d833ddc8f6c743b05955",
                "11b00000000000000000000000000000000000000000000000000000000000000",
            )
        );
    }
}
