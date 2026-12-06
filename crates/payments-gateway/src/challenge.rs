use crate::{coordinator::PaymentReceipt, display_hex, merkle::keccak, Error, Result};
use commonware_clearing::bajillion::{Challenge, Row};
use commonware_codec::Encode;
use commonware_cryptography::{ed25519::PrivateKey, Sha256, Signer};
use payments_client::Namespace;
use payments_commonware::approval::{assemble_close, checkpoint_after_close, genesis_checkpoint};
use serde::Serialize;

#[derive(Serialize)]
pub struct OmissionReport {
    pub epoch: u64,
    pub receipt_amount: String,
    pub closed_amount: String,
    pub matrix_root: String,
    pub proof_hash: String,
    pub opening_verified: bool,
    pub challenge_verified: bool,
    pub would_halt_escrow: bool,
}

pub fn simulate_omission_challenge(
    receipt: PaymentReceipt,
    rows: Vec<Row<commonware_cryptography::ed25519::PublicKey, u64>>,
    operator: &PrivateKey,
    namespace: &Namespace,
) -> Result<OmissionReport> {
    let epoch = receipt.state.epoch;
    if !receipt.verify::<Sha256>(namespace, &operator.public_key()) {
        return Err(Error::Conflict("invalid omission demo receipt"));
    }
    let rogue = assemble_close(
        epoch,
        rows.into_iter()
            .filter(|row| row.account != receipt.state.account)
            .collect(),
        operator,
        namespace,
    )
    .map_err(|_| Error::Conflict("could not assemble simulated omission close"))?
    .close;
    let matrix = checkpoint_after_close(&rogue, &genesis_checkpoint()).matrix;
    let root = matrix.root();
    let opening = matrix.open(&receipt.state.account, &receipt.receiver);
    let closed = opening
        .verify::<Sha256>(&root, &receipt.state.account, &receipt.receiver)
        .map_err(|_| Error::Conflict("invalid omission opening"))?;
    let challenge = Challenge { receipt, opening };
    challenge
        .verify::<Sha256>(namespace, &operator.public_key(), epoch, &root)
        .map_err(|_| Error::Conflict("omission proof did not verify"))?;
    Ok(OmissionReport {
        epoch,
        receipt_amount: challenge.receipt.amount.to_string(),
        closed_amount: closed.to_string(),
        matrix_root: display_hex(root.as_ref()),
        proof_hash: display_hex(&keccak(&challenge.encode())),
        opening_verified: true,
        challenge_verified: true,
        would_halt_escrow: true,
    })
}
