use commonware_clearing::bajillion::{Amounts, Epoch, Request, State, States};
use commonware_cryptography::{
    ed25519::{PrivateKey, PublicKey},
    sha256::Digest,
    Sha256, Signer,
};
use payments_core::{scenario::Scenario, trace::Payment};
use std::collections::HashMap;

pub use commonware_clearing::bajillion::Namespace;

pub const NAMESPACE_BYTES: &[u8] = b"_PAYMENTS_BENCH_BAJILLION";
pub const FIRST_EPOCH: Epoch = 1;
pub const OPERATOR_SEED: u64 = u64::MAX;

pub type Map = Amounts<PublicKey, u64>;
pub type SignedRequest = Request<PublicKey, Digest, u64>;
type SenderState = State<PublicKey, Digest>;

/// A signed request and the sender state it would advance to if accepted.
pub struct Prepared {
    request: SignedRequest,
    payer: u32,
    states: States<PublicKey, Digest, u64>,
}

impl Prepared {
    /// Borrows the signed request without recording an outcome.
    pub fn signed_request(&self) -> &SignedRequest {
        &self.request
    }
}

/// Builds sender-signed Bajillion requests from trace payments.
pub struct Client {
    keys: Vec<PrivateKey>,
    accounts: Vec<PublicKey>,
    namespace: Namespace,
    epoch: Epoch,
    latest: HashMap<u32, (SenderState, Map)>,
    previous: HashMap<u32, Digest>,
    empty_root: Digest,
}

impl Client {
    /// Creates the sender keys and starts at the first epoch.
    pub fn new(scenario: &Scenario, namespace: Namespace) -> Self {
        let keys: Vec<PrivateKey> = (0..scenario.accounts as u64)
            .map(PrivateKey::from_seed)
            .collect();
        let accounts: Vec<PublicKey> = keys.iter().map(Signer::public_key).collect();
        let empty_root = Map::empty().root::<Sha256>();

        Self {
            keys,
            accounts,
            namespace,
            epoch: FIRST_EPOCH,
            latest: HashMap::new(),
            previous: HashMap::new(),
            empty_root,
        }
    }

    /// Returns the public accounts derived from the sender keys.
    pub fn accounts(&self) -> &[PublicKey] {
        &self.accounts
    }

    /// Returns the epoch used by newly prepared requests.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// Builds a request extending the sender's latest accepted state.
    pub fn prepare(&self, payment: &Payment) -> Option<Prepared> {
        let payer = payment.payer as usize;
        let payee = payment.payee as usize;
        let key = self.keys.get(payer)?;
        let payer_account = self.accounts.get(payer)?.clone();
        let receiver = self.accounts.get(payee)?.clone();
        let batch = Map::new([(receiver, payment.amount)]).ok()?;
        let states = SignedRequest::states::<Sha256>(
            self.epoch,
            payer_account,
            batch,
            self.latest
                .get(&payment.payer)
                .map(|(state, payments)| (state, payments)),
            self.previous
                .get(&payment.payer)
                .unwrap_or(&self.empty_root),
        )
        .ok()?;
        let request = states.sign(key, &self.namespace);

        Some(Prepared {
            request,
            payer: payment.payer,
            states,
        })
    }

    /// Records the operator's outcome and returns the signed request.
    pub fn record(&mut self, prepared: Prepared, accepted: bool) -> SignedRequest {
        let Prepared {
            request,
            payer,
            states,
        } = prepared;
        if accepted {
            self.latest.insert(payer, (states.current, states.payments));
        }
        request
    }

    /// Starts a fresh epoch, carrying roots only for senders active in the ending epoch.
    pub fn roll_epoch(&mut self) {
        self.previous = self
            .latest
            .drain()
            .map(|(payer, (state, _))| (payer, state.payments))
            .collect();
        self.epoch += 1;
    }
}

#[cfg(test)]
mod tests;
