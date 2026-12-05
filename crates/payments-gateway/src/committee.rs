use crate::{
    display_hex,
    merkle::keccak,
    settlement::{address_word, delta_hash, wide, word, NetworkInfo},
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
    digest_with_deltas(
        network,
        manifest,
        delta_hash(&manifest.payer_debits),
        delta_hash(&manifest.withdrawals),
    )
}

fn digest_with_deltas(
    network: &NetworkInfo,
    manifest: &Manifest,
    debits: Hash,
    withdrawals: Hash,
) -> Hash {
    let words = [
        word(network.chain_id),
        address_word(network.escrow),
        word(manifest.epoch),
        manifest.claim_root,
        manifest.matrix_root,
        wide(manifest.total_payout),
        debits,
        withdrawals,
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
            payer_debits: vec![],
            withdrawals: vec![],
            active_pairs: 0,
        };
        let digest = digest_with_deltas(&network, &manifest, word(5), word(6));
        assert_eq!(
            hex::encode(digest),
            "6175f93433989a23ff939e2b8b60f55e8d69061eaef63c0bf1f4daead3381847"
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
                "9a2988a20347f65164af207ee655603c8ae24a93a240e6a60acf341f0a05066854",
                "d240078b6fe76794852775e39794b5aa04fd849abe8fef4278ceb632646b6c",
                "1c00000000000000000000000000000000000000000000000000000000000000",
                "0000000000000000000000000000000000000000000000000000000000000041",
                "dd3b04384dc1e7ac36cdb5cdf6f92888c8a3cefbfbd96403d49d82385be78eee",
                "097bfa5e4f5a23703e00f4da0c0bcd11b7c39981eb25d7b3db49ac2c02ed17b4",
                "1b00000000000000000000000000000000000000000000000000000000000000",
            )
        );
    }
}
