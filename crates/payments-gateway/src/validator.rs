use crate::{
    challenge::OmissionReport,
    committee::{challenge_digest, close_digest, sign},
    coordinator::{project_close, PaymentReceipt},
    da::{ClearingContext, DaCloseBundle},
    display_hex,
    merkle::keccak,
    parse_hex,
    registry::key,
    settlement::{word, NetworkInfo},
    x402, Address, Error, Hash, Result,
};
use axum::{
    extract::{DefaultBodyLimit, State},
    routing::{get, post},
    Json, Router,
};
use commonware_clearing::bajillion::{Challenge, Limits};
use commonware_codec::{Copying, Decode, Encode};
use commonware_cryptography::Sha256;
use payments_client::Namespace;
use payments_commonware::approval::{
    check_close, checkpoint_after_close, genesis_checkpoint, CloseCheckpoint, SignedClose,
};
use secp256k1::{PublicKey, Secp256k1, SecretKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::Arc, time::Duration};

pub(crate) const VALIDATOR_TIMEOUT: Duration = Duration::from_secs(4);
const BUNDLE_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignedAttestation {
    pub validator_address: String,
    pub signature: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChallengeRequest {
    pub da_bundle: DaCloseBundle,
    pub receipt: String,
    pub claimed_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulated_omitted_close: Option<String>,
}

pub struct IndependentValidator {
    key: SecretKey,
    address: Address,
    context: ClearingContext,
    namespace: Namespace,
    rpc: reqwest::Url,
    client: reqwest::Client,
}

impl IndependentValidator {
    pub async fn connect(secret: [u8; 32], context: ClearingContext, rpc: &str) -> Result<Self> {
        let key =
            SecretKey::from_slice(&secret).map_err(|_| Error::Invalid("invalid validator key"))?;
        let address = signer_address(&PublicKey::from_secret_key(&Secp256k1::new(), &key));
        context.registry_snapshot.validate()?;
        crate::registry::key(&context.operator)?;
        let namespace = namespace(&context)?;
        let rpc =
            reqwest::Url::parse(rpc).map_err(|_| Error::Invalid("invalid validator RPC URL"))?;
        let client = reqwest::Client::builder()
            .timeout(VALIDATOR_TIMEOUT)
            .build()
            .map_err(|_| Error::Invalid("unable to initialize validator HTTP client"))?;
        let validator = Self {
            key,
            address,
            context,
            namespace,
            rpc,
            client,
        };
        let chain_id = validator.rpc("eth_chainId", json!([])).await?;
        if chain_id
            .as_str()
            .and_then(|hex| u64::from_str_radix(hex.trim_start_matches("0x"), 16).ok())
            != Some(validator.context.chain_id)
        {
            return Err(Error::Conflict(
                "validator RPC chain does not match pinned context",
            ));
        }
        Ok(validator)
    }

    pub fn address(&self) -> Address {
        self.address
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let result = self
            .client
            .post(self.rpc.clone())
            .json(&json!({"jsonrpc":"2.0","method":method,"id":1,"params":params}))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| Error::Settlement("validator RPC unavailable".into()))?
            .json::<Value>()
            .await
            .map_err(|_| Error::Settlement("invalid validator RPC response".into()))?;
        result
            .get("result")
            .cloned()
            .ok_or_else(|| Error::Settlement("validator RPC returned no result".into()))
    }

    async fn root(&self, function: &str, epoch: u64) -> Result<Hash> {
        let data = [&keccak(function.as_bytes())[..4], &word(epoch)].concat();
        let result = self
            .rpc(
                "eth_call",
                json!([{
            "to": display_hex(&self.context.escrow_address), "data":display_hex(&data)
        }, "latest"]),
            )
            .await?;
        parse_hex(result.as_str().unwrap_or_default())
    }

    async fn verify(&self, bundle: &DaCloseBundle) -> Result<CloseCheckpoint> {
        if bundle.body.context != self.context {
            return Err(Error::Conflict(
                "DA context does not match the validator's pinned context",
            ));
        }
        let next = verify_close(bundle, &self.namespace)?;
        if bundle.body.prev_epoch != 0
            && self
                .root("epochMatrixRoots(uint64)", bundle.body.prev_epoch)
                .await?
                != bundle.body.prev_matrix_root
        {
            return Err(Error::Conflict(
                "DA parent matrix root does not match settled chain state",
            ));
        }
        Ok(next)
    }

    async fn attest(&self, bundle: DaCloseBundle) -> Result<SignedAttestation> {
        self.verify(&bundle).await?;
        let network = NetworkInfo::new(self.context.chain_id, self.context.escrow_address);
        Ok(self.sign(close_digest(&network, &bundle.body.manifest)))
    }

    async fn attest_challenge(&self, request: ChallengeRequest) -> Result<SignedAttestation> {
        if request.simulated_omitted_close.is_some() {
            return Err(Error::Conflict(
                "simulated closes cannot authorize an escrow halt",
            ));
        }
        let next = self.verify(&request.da_bundle).await?;
        let manifest = &request.da_bundle.body.manifest;
        let (matrix, claim) = tokio::try_join!(
            self.root("epochMatrixRoots(uint64)", request.claimed_epoch),
            self.root("epochClaimRoots(uint64)", request.claimed_epoch),
        )?;
        if matrix != manifest.matrix_root
            || claim != manifest.claim_root
            || matrix == [0; 32]
            || claim == [0; 32]
        {
            return Err(Error::Conflict(
                "challenge bundle does not match settled on-chain roots",
            ));
        }
        let (_, proof_hash) = prove_omission(&request, &self.namespace, &next)?;
        let network = NetworkInfo::new(self.context.chain_id, self.context.escrow_address);
        Ok(self.sign(challenge_digest(
            &network,
            request.claimed_epoch,
            proof_hash,
        )))
    }

    fn sign(&self, digest: Hash) -> SignedAttestation {
        SignedAttestation {
            validator_address: display_hex(&self.address),
            signature: display_hex(&sign(digest, &self.key)),
        }
    }
}

pub(crate) fn signer_address(public: &PublicKey) -> Address {
    keccak(&public.serialize_uncompressed()[1..])[12..]
        .try_into()
        .unwrap()
}

fn namespace(context: &ClearingContext) -> Result<Namespace> {
    let bytes = x402::unbase64(&context.namespace, 512)?;
    if bytes.is_empty() {
        return Err(Error::Invalid("empty validator namespace"));
    }
    Ok(Namespace::new(&bytes))
}

fn decode_close(encoded: &str, context: &ClearingContext) -> Result<SignedClose> {
    let bytes = hex::decode(encoded.strip_prefix("0x").unwrap_or(encoded))
        .map_err(|_| Error::Invalid("invalid DA close encoding"))?;
    let limits = Limits {
        rows: context.registry_snapshot.agents.len(),
        receivers: context.registry_snapshot.publishers.len(),
        withdrawals: 0,
    };
    SignedClose::decode_cfg(Copying(&bytes), &limits)
        .map_err(|_| Error::Invalid("invalid Commonware close"))
}

fn verify_close(bundle: &DaCloseBundle, namespace: &Namespace) -> Result<CloseCheckpoint> {
    bundle.verify_hash()?;
    let body = &bundle.body;
    let context = &body.context;
    let manifest = &body.manifest;
    let genesis = genesis_checkpoint();
    let parent = if let Some(previous) = &body.previous_close {
        if body.prev_epoch == 0 {
            return Err(Error::Invalid("unexpected DA genesis parent close"));
        }
        checkpoint_after_close(&decode_close(previous, context)?, &genesis)
    } else {
        genesis
    };
    if parent.summary.epoch != body.prev_epoch
        || parent.summary.matrix.as_ref() != body.prev_matrix_root
    {
        return Err(Error::Conflict(
            "DA parent close does not match parent matrix root",
        ));
    }
    let close = decode_close(&body.close, context)?;
    let next = check_close(&close, namespace, &key(&context.operator)?, &parent)
        .ok_or(Error::Conflict("Commonware close validation failed"))?;
    let mut seen = BTreeSet::new();
    for (payer, amount) in &manifest.withdrawals {
        if *amount == 0
            || !seen.insert(payer)
            || !context
                .registry_snapshot
                .agents
                .values()
                .any(|agent| agent.payer_address == *payer)
        {
            return Err(Error::Conflict(
                "invalid cooperative withdrawal in DA close",
            ));
        }
    }
    let (projected, _) = project_close(
        &close,
        &context.registry_snapshot,
        context.chain_id,
        context.escrow_address,
        next.summary.matrix.as_ref().try_into().unwrap(),
        &manifest.withdrawals,
    )?;
    if &projected != manifest {
        return Err(Error::Conflict(
            "DA manifest differs from independently validated close",
        ));
    }
    Ok(next)
}

pub(crate) fn challenge_evidence(request: &ChallengeRequest) -> Result<(OmissionReport, Hash)> {
    let namespace = namespace(&request.da_bundle.body.context)?;
    let next = verify_close(&request.da_bundle, &namespace)?;
    prove_omission(request, &namespace, &next)
}

fn prove_omission(
    request: &ChallengeRequest,
    namespace: &Namespace,
    next: &CloseCheckpoint,
) -> Result<(OmissionReport, Hash)> {
    if request.claimed_epoch != next.summary.epoch {
        return Err(Error::Conflict("challenge epoch does not match close"));
    }
    let bytes = x402::unbase64(&request.receipt, x402::MAX_REQUEST)?;
    let receipt = PaymentReceipt::decode_cfg(Copying(&bytes), &())
        .map_err(|_| Error::Invalid("invalid Commonware receipt"))?;
    let operator = key(&request.da_bundle.body.context.operator)?;
    if !receipt.verify::<Sha256>(namespace, &operator) {
        return Err(Error::Conflict("receipt verification failed"));
    }
    let root = next.matrix.root();
    let opening = next.matrix.open(&receipt.state.account, &receipt.receiver);
    let closed = opening
        .verify::<Sha256>(&root, &receipt.state.account, &receipt.receiver)
        .map_err(|_| Error::Conflict("omission opening verification failed"))?;
    let challenge = Challenge { receipt, opening };
    challenge
        .verify::<Sha256>(namespace, &operator, request.claimed_epoch, &root)
        .map_err(|_| Error::Conflict("receipt does not prove an omission from this close"))?;
    let proof_hash = keccak(&challenge.encode());
    Ok((
        OmissionReport {
            epoch: request.claimed_epoch,
            receipt_amount: challenge.receipt.amount.to_string(),
            closed_amount: closed.to_string(),
            matrix_root: display_hex(root.as_ref()),
            proof_hash: display_hex(&proof_hash),
            opening_verified: true,
            challenge_verified: true,
            would_halt_escrow: true,
        },
        proof_hash,
    ))
}

pub fn router(validator: IndependentValidator) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/attest", post(attest))
        .route("/attest-challenge", post(attest_challenge))
        .layer(DefaultBodyLimit::max(BUNDLE_LIMIT))
        .with_state(Arc::new(validator))
}

async fn health(State(validator): State<Arc<IndependentValidator>>) -> Json<Value> {
    Json(json!({"validator_address":display_hex(&validator.address()),"status":"ok"}))
}

async fn attest(
    State(validator): State<Arc<IndependentValidator>>,
    Json(bundle): Json<DaCloseBundle>,
) -> Result<Json<SignedAttestation>> {
    Ok(Json(validator.attest(bundle).await?))
}

async fn attest_challenge(
    State(validator): State<Arc<IndependentValidator>>,
    Json(request): Json<ChallengeRequest>,
) -> Result<Json<SignedAttestation>> {
    Ok(Json(validator.attest_challenge(request).await?))
}
