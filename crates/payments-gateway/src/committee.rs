use crate::{
    da::DaCloseBundle,
    parse_hex,
    validator::{signer_address, ChallengeRequest, SignedAttestation, VALIDATOR_TIMEOUT},
};
use crate::{
    display_hex,
    merkle::keccak,
    settlement::{address_word, delta_hash, wide, word, NetworkInfo},
    Address, Error, Hash, Manifest, Result,
};
use secp256k1::{
    ecdsa::{RecoverableSignature, RecoveryId},
    Message, PublicKey, Secp256k1, SecretKey,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, thread, time::Duration};
use tokio::task::JoinSet;

pub(crate) const THRESHOLD: usize = 2;
const HEALTH_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
struct ValidatorHealth {
    status: String,
    validator_address: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CommitteeAttestation {
    pub threshold: usize,
    pub total_validators: usize,
    pub signers: Vec<String>,
    pub verifier_proof_hex: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validators: Vec<ValidatorStatus>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ValidatorStatus {
    pub address: String,
    pub mode: String,
    pub status: String,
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
            validators: vec![],
        })
    }
}

pub struct RemoteCommittee {
    validators: [(Address, reqwest::Url); 3],
    client: reqwest::Client,
}

impl RemoteCommittee {
    pub fn new(addresses: [Address; 3], urls: [&str; 3]) -> Result<Self> {
        if addresses.contains(&[0; 20]) || addresses.iter().collect::<BTreeSet<_>>().len() != 3 {
            return Err(Error::Invalid(
                "remote validator addresses must be distinct",
            ));
        }
        let [a, b, c] = urls.map(|url| {
            let url = reqwest::Url::parse(url)
                .map_err(|_| Error::Invalid("invalid remote validator URL"))?;
            if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
                return Err(Error::Invalid("remote validator URL must be HTTP(S)"));
            }
            Ok(url)
        });
        let [a, b, c] = [a?, b?, c?];
        let client = reqwest::Client::builder()
            .timeout(VALIDATOR_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Invalid("could not configure remote validator client"))?;
        let [x, y, z] = addresses;
        Ok(Self {
            validators: [(x, a), (y, b), (z, c)],
            client,
        })
    }

    pub fn addresses(&self) -> [String; 3] {
        self.validators
            .each_ref()
            .map(|(address, _)| display_hex(address))
    }

    pub(crate) async fn healthy_validators(&self) -> usize {
        let mut probes = JoinSet::new();
        for (address, base) in &self.validators {
            let address = display_hex(address);
            let request = self
                .client
                .get(validator_endpoint(base, "health"))
                .timeout(HEALTH_TIMEOUT);
            probes.spawn(async move {
                let health = request
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<ValidatorHealth>()
                    .await?;
                Ok::<_, reqwest::Error>(
                    health.status == "ok" && health.validator_address == address,
                )
            });
        }
        let mut healthy = 0;
        while let Some(probe) = probes.join_next().await {
            healthy += usize::from(matches!(probe, Ok(Ok(true))));
        }
        healthy
    }

    pub(crate) fn accepts_attestation(&self, attestation: &CommitteeAttestation) -> bool {
        let addresses = self.addresses();
        let unique: BTreeSet<_> = attestation.signers.iter().collect();
        !attestation.validators.is_empty()
            && unique.len() >= THRESHOLD
            && unique.len() == attestation.signers.len()
            && unique.into_iter().all(|signer| addresses.contains(signer))
    }

    pub async fn attest_close(&self, bundle: &DaCloseBundle) -> Result<CommitteeAttestation> {
        let body = &bundle.body;
        let net = NetworkInfo::new(body.context.chain_id, body.context.escrow_address);
        self.collect("attest", bundle, close_digest(&net, &body.manifest))
            .await
    }

    pub async fn attest_challenge(
        &self,
        request: &ChallengeRequest,
        hash: Hash,
    ) -> Result<CommitteeAttestation> {
        let context = &request.da_bundle.body.context;
        let net = NetworkInfo::new(context.chain_id, context.escrow_address);
        self.collect(
            "attest-challenge",
            request,
            challenge_digest(&net, request.claimed_epoch, hash),
        )
        .await
    }

    async fn collect(
        &self,
        endpoint: &str,
        request: &impl Serialize,
        digest: Hash,
    ) -> Result<CommitteeAttestation> {
        let mut tasks = JoinSet::new();
        let mut validators = self.addresses().map(|address| ValidatorStatus {
            address,
            mode: "remote".into(),
            status: "not_needed".into(),
        });
        for (i, (address, base)) in self.validators.iter().enumerate() {
            let req = self
                .client
                .post(validator_endpoint(base, endpoint))
                .json(request);
            let address = *address;
            tasks.spawn(async move {
                let Ok(response) = req.send().await else {
                    return (i, "offline", None);
                };
                if !response.status().is_success() {
                    return (i, "rejected", None);
                }
                let signature =
                    response
                        .json::<SignedAttestation>()
                        .await
                        .ok()
                        .and_then(|response| {
                            let signature = parse_hex(&response.signature).ok()?;
                            (parse_hex(&response.validator_address).ok() == Some(address)
                                && recovered_address(digest, &signature) == Some(address))
                            .then_some(signature)
                        });
                (
                    i,
                    if signature.is_some() {
                        "signed"
                    } else {
                        "rejected"
                    },
                    signature,
                )
            });
        }
        let mut accepted = Vec::new();
        while let Some(result) = tasks.join_next().await {
            let (i, status, signature) =
                result.map_err(|_| Error::Conflict("validator task failed"))?;
            validators[i].status = status.into();
            if let Some(signature) = signature {
                accepted.push((i, signature));
            }
            if accepted.len() == THRESHOLD {
                break;
            }
        }
        if accepted.len() < THRESHOLD {
            return Err(Error::Conflict("remote validator quorum unavailable"));
        }
        accepted.sort_by_key(|(i, _)| *i);
        let (signers, signatures): (Vec<_>, Vec<_>) = accepted
            .into_iter()
            .map(|(i, signature)| (validators[i].address.clone(), signature))
            .unzip();
        Ok(CommitteeAttestation {
            threshold: THRESHOLD,
            total_validators: self.validators.len(),
            signers,
            verifier_proof_hex: display_hex(&encode_signatures(&signatures)),
            validators: validators.into(),
        })
    }
}

fn validator_endpoint(base: &reqwest::Url, endpoint: &str) -> reqwest::Url {
    let mut url = base.clone();
    url.path_segments_mut()
        .expect("HTTP validator origin")
        .pop_if_empty()
        .push(endpoint);
    url
}

fn recovered_address(digest: Hash, signature: &[u8; 65]) -> Option<Address> {
    let id = RecoveryId::from_i32(i32::from(signature[64].checked_sub(27)?)).ok()?;
    if signature[64] > 28 {
        return None;
    }
    let signature = RecoverableSignature::from_compact(&signature[..64], id).ok()?;
    let standard = signature.to_standard();
    let mut normalized = standard;
    normalized.normalize_s();
    if standard != normalized {
        return None;
    }
    let key = Secp256k1::new()
        .recover_ecdsa(&Message::from_digest(digest), &signature)
        .ok()?;
    Some(signer_address(&key))
}

pub(crate) fn close_digest(network: &NetworkInfo, manifest: &Manifest) -> Hash {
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
    personal_digest(&words)
}

pub(crate) fn challenge_digest(network: &NetworkInfo, epoch: u64, proof_hash: Hash) -> Hash {
    personal_digest(&[
        word(network.chain_id),
        address_word(network.escrow),
        keccak(b"BAJILLION_CHALLENGE_V1"),
        word(epoch),
        proof_hash,
    ])
}

fn personal_digest(words: &[[u8; 32]]) -> Hash {
    let payload = keccak(&words.concat());
    keccak(&[b"\x19Ethereum Signed Message:\n32".as_slice(), &payload].concat())
}

pub(crate) fn sign(digest: Hash, key: &SecretKey) -> [u8; 65] {
    let (recovery, compact) = Secp256k1::new()
        .sign_ecdsa_recoverable(&Message::from_digest(digest), key)
        .serialize_compact();
    let mut signature = [0; 65];
    signature[..64].copy_from_slice(&compact);
    signature[64] = 27 + recovery.to_i32() as u8;
    signature
}

pub(crate) fn encode_signatures(signatures: &[[u8; 65]]) -> Vec<u8> {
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
    fn validator_endpoints_preserve_path_prefix() {
        for base in [
            "https://validator.example/committee%20v1",
            "https://validator.example/committee%20v1/",
        ] {
            let base = reqwest::Url::parse(base).unwrap();
            for endpoint in ["attest", "attest-challenge"] {
                assert_eq!(
                    validator_endpoint(&base, endpoint).path(),
                    format!("/committee%20v1/{endpoint}")
                );
            }
        }
    }

    #[test]
    fn matches_foundry_challenge_vector() {
        let mut escrow = [0; 20];
        escrow[18..].copy_from_slice(&[0x12, 0x34]);
        let digest = challenge_digest(&NetworkInfo::new(296, escrow), 1, word(7));
        assert_eq!(
            hex::encode(digest),
            "72c757970bb56dcb6b0b6efb9dc920525b5e5ce2dd5bd71eedce3371e2f0b9ed"
        );
        let signatures = [1, 2].map(|id| sign(digest, &SecretKey::from_slice(&word(id)).unwrap()));
        assert_eq!(
            hex::encode(encode_signatures(&signatures)),
            concat!(
                "0000000000000000000000000000000000000000000000000000000000000020",
                "0000000000000000000000000000000000000000000000000000000000000002",
                "0000000000000000000000000000000000000000000000000000000000000040",
                "00000000000000000000000000000000000000000000000000000000000000c0",
                "0000000000000000000000000000000000000000000000000000000000000041",
                "c66804876af46475d9884e35635e3610f85a708c3e80204a669cc963f40abaaf57",
                "0ee309db7b07be737be0ad1f9c5975a7eb0c6b478e9fd854da53ccb565b533",
                "1b00000000000000000000000000000000000000000000000000000000000000",
                "0000000000000000000000000000000000000000000000000000000000000041",
                "b642b7cb3c61ad46866a75f71906f12d766e63bda39ae4af85f815826cc4be8a36",
                "b71e003f3ff7a7b1e9504ac5aa0c1c28f02f93a501f91ab4ff722c23db0a3b",
                "1b00000000000000000000000000000000000000000000000000000000000000",
            )
        );
    }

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
