//! Partial Bajillion adapter over the store-free helpers of `commonware-clearing`.
//!
//! Covered, with the crate's own functions: the sender's states and signatures
//! (`Request::states`, `States::sign`), the operator's acknowledgement path (`Request::verify`,
//! `Verified::admit`, `State::acknowledge`), the operator's close (`Close::assemble`) and the
//! validator's check (`Close::check`).
//!
//! Not covered: `Checked::settle` and `Proposal::apply` (QMDB balances and payout log),
//! certificates, the ledger, receipts, challenges, deposits and withdrawals. Balances here are a
//! plain vector updated with `Flow::settle`, and the checkpoint's balances root is a placeholder.
//! Results from this adapter are partial native-guarantee results: the operator countersignature
//! and the signed-close check stay on (the crate has no switch for them), so they must not be
//! placed in the normalized-mechanism layer beside the baselines.
//!
//! One close of the harness is one Bajillion epoch. Duplicate, sequence and funds rules are the
//! deployment's admission policy and come from `payments_core`, so decisions match the reference
//! ledger. The payer's authorization is its Bajillion state signature, not the trace signature.

mod spin_pool;

use commonware_clearing::bajillion::{
    Admission as Admitted, Amounts, Checkpoint, Close, Epoch, Flow, Matrix, Namespace, Queue,
    Request, Row, State, Summary, Withdrawal,
};
use commonware_codec::EncodeSize;
use commonware_cryptography::{
    ed25519::{PrivateKey, PublicKey, Signature},
    sha256::Digest,
    Sha256, Signer,
};
use commonware_parallel::{rayon::ThreadPoolBuilder, Rayon, Sequential};
use payments_core::ledger::{Decision, Reason};
use payments_core::scenario::Scenario;
use payments_core::strategy::{Admission, ApplyError, Artifact, Strategy};
use payments_core::trace::Payment;
use spin_pool::SpinPool;
use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::sync::Mutex;

const NAMESPACE: &[u8] = b"_PAYMENTS_BENCH_BAJILLION";
const OPERATOR_SEED: u64 = u64::MAX;
const FIRST_EPOCH: Epoch = 1;

type Map = Amounts<PublicKey, u64>;
type SignedRequest = Request<PublicKey, Digest, u64>;
type SenderState = State<PublicKey, Digest>;
type SignedClose = Close<PublicKey, PublicKey, u64>;
/// A signed close with each touched account's flow, as `Close::assemble` returns them.
type Held = (SignedClose, Vec<(PublicKey, Flow<u64>)>);

/// A payer's latest countersigned state in the open epoch.
struct Latest {
    state: SenderState,
    payments: Map,
    signature: Signature,
    /// The operator's countersignature, which a deployment returns to the sender.
    #[allow(dead_code)]
    acknowledgement: Option<Signature>,
}

/// Work the adapter did, for reporting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub requests_verified: u64,
    pub states_acknowledged: u64,
    pub closes_checked: u64,
    /// Accepted payments whose Bajillion admission failed. Always zero for a correct adapter.
    pub faults: u64,
}

pub struct BajillionPartial {
    scenario: Scenario,
    namespace: Namespace,
    operator: PrivateKey,
    operator_public: PublicKey,
    accounts: Vec<PublicKey>,
    index: HashMap<PublicKey, u32>,
    empty_root: Digest,
    /// One request per trace position, built by the simulated senders before timing.
    requests: Vec<Option<SignedRequest>>,
    cursor: usize,
    admission: Admission,
    epoch: Epoch,
    latest: BTreeMap<u32, Latest>,
    /// Root of each payer's row in the last close.
    previous: HashMap<u32, Digest>,
    pending: usize,
    held: Option<Held>,
    checkpoint: Checkpoint<PublicKey, Sha256, u64>,
    settled: Vec<u64>,
    counters: Counters,
    workers: u32,
    parallel: Option<Rayon>,
    pool: Option<SpinPool>,
}

fn empty_queue(epoch: Epoch) -> Queue<PublicKey, u64> {
    Queue {
        epoch,
        deposits: Vec::new(),
        required_deposits: 0,
        forced_withdrawals: Vec::new(),
        required_forced_withdrawals: 0,
    }
}

fn genesis() -> Checkpoint<PublicKey, Sha256, u64> {
    Checkpoint {
        // The balances root is a placeholder: no QMDB balances database exists here.
        summary: Summary::genesis::<PublicKey, u64>(Digest::from([0; 32])),
        matrix: Matrix::empty(),
    }
}

impl BajillionPartial {
    /// Builds the adapter and every sender request for `payments`.
    ///
    /// `decisions` are the reference decisions and `batch_size` is the number of accepted
    /// payments per close. A sender extends its payment map only after an accepted payment and
    /// starts a new map after each close, so it must know both. The harness must close exactly
    /// when `batch_size` accepted payments are pending.
    pub fn new(
        scenario: &Scenario,
        payments: &[Payment],
        decisions: &[Decision],
        batch_size: usize,
    ) -> Self {
        assert_eq!(payments.len(), decisions.len(), "one decision per payment");
        assert!(batch_size > 0, "batch size must be positive");
        let count = scenario.accounts as usize;
        let keys: Vec<PrivateKey> = (0..count as u64).map(PrivateKey::from_seed).collect();
        let accounts: Vec<PublicKey> = keys.iter().map(Signer::public_key).collect();
        let index = accounts
            .iter()
            .enumerate()
            .map(|(position, account)| (account.clone(), position as u32))
            .collect();
        let namespace = Namespace::new(NAMESPACE);
        let empty_root = Map::empty().root::<Sha256>();

        let mut requests = Vec::with_capacity(payments.len());
        let mut latest: HashMap<u32, (SenderState, Map)> = HashMap::new();
        let mut previous: HashMap<u32, Digest> = HashMap::new();
        let mut epoch = FIRST_EPOCH;
        let mut pending = 0;
        for (payment, decision) in payments.iter().zip(decisions) {
            let payer = payment.payer as usize;
            let payee = payment.payee as usize;
            let states = (payer < count && payee < count)
                .then(|| Map::new([(accounts[payee].clone(), payment.amount)]).ok())
                .flatten()
                .and_then(|batch| {
                    SignedRequest::states::<Sha256>(
                        epoch,
                        accounts[payer].clone(),
                        batch,
                        latest
                            .get(&payment.payer)
                            .map(|(state, payments)| (state, payments)),
                        previous.get(&payment.payer).unwrap_or(&empty_root),
                    )
                    .ok()
                });
            let Some(states) = states else {
                requests.push(None);
                continue;
            };
            requests.push(Some(states.sign(&keys[payer], &namespace)));
            if *decision == Decision::Accepted {
                latest.insert(payment.payer, (states.current, states.payments));
                pending += 1;
                if pending == batch_size {
                    previous = latest
                        .drain()
                        .map(|(payer, (state, _))| (payer, state.payments))
                        .collect();
                    epoch += 1;
                    pending = 0;
                }
            }
        }

        let admission = Admission::new(scenario);
        let settled = admission.balances().to_vec();
        let operator = PrivateKey::from_seed(OPERATOR_SEED);
        let operator_public = operator.public_key();
        Self {
            scenario: scenario.clone(),
            namespace,
            operator,
            operator_public,
            accounts,
            index,
            empty_root,
            requests,
            cursor: 0,
            admission,
            epoch: FIRST_EPOCH,
            latest: BTreeMap::new(),
            previous: HashMap::new(),
            pending: 0,
            held: None,
            checkpoint: genesis(),
            settled,
            counters: Counters::default(),
            workers: 1,
            parallel: None,
            pool: None,
        }
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }
}

impl Strategy for BajillionPartial {
    fn name(&self) -> &'static str {
        "bajillion-partial"
    }

    /// The operator's path: verify the sender's state signature, apply the admission policy,
    /// admit the state against the sender's record and countersign it.
    fn submit(&mut self, payment: &Payment) -> Decision {
        let Some(request) = self.requests.get(self.cursor) else {
            return Decision::Rejected(Reason::Malformed);
        };
        self.cursor += 1;
        let epoch = self.epoch;
        let namespace = &self.namespace;
        let counters = &mut self.counters;
        let mut verified = None;
        let decision = self.admission.admit_with(payment, || match request {
            // No request could be formed; the admission policy classifies the payment.
            None => true,
            Some(request) => {
                counters.requests_verified += 1;
                verified = request.verify::<Sha256>(namespace, epoch).ok();
                verified.is_some()
            }
        });
        if decision != Decision::Accepted {
            return decision;
        }
        let latest = self.latest.get(&payment.payer);
        let admitted = verified.and_then(|verified| {
            verified
                .admit::<Sha256>(
                    latest.map(|latest| (&latest.state, &latest.payments)),
                    self.previous
                        .get(&payment.payer)
                        .unwrap_or(&self.empty_root),
                )
                .ok()
        });
        let Some(Admitted::New {
            state,
            payments,
            signature,
        }) = admitted
        else {
            self.counters.faults += 1;
            return Decision::Rejected(Reason::Malformed);
        };
        let acknowledgement = state.acknowledge(&self.operator, &self.namespace);
        self.counters.states_acknowledged += 1;
        self.latest.insert(
            payment.payer,
            Latest {
                state,
                payments,
                signature,
                acknowledgement: Some(acknowledgement),
            },
        );
        self.pending += 1;
        decision
    }

    fn set_workers(&mut self, workers: u32) {
        let workers = workers.max(1);
        if workers == self.workers {
            return;
        }
        self.workers = workers;
        if workers > 1 {
            let count = NonZeroUsize::new(workers as usize).expect("workers > 1");
            self.parallel =
                Some(Rayon::new(ThreadPoolBuilder::new(count)).expect("commonware rayon pool"));
            self.pool = Some(SpinPool::new(workers as usize));
        } else {
            self.parallel = None;
            self.pool = None;
        }
    }

    fn submit_chunk(&mut self, payments: &[Payment]) -> Vec<Decision> {
        let Some(pool) = self.pool.as_ref() else {
            return payments
                .iter()
                .map(|payment| self.submit(payment))
                .collect();
        };
        if payments.len() <= 1 {
            return payments
                .iter()
                .map(|payment| self.submit(payment))
                .collect();
        }
        let start = self.cursor;
        let end = (start + payments.len()).min(self.requests.len());
        let req_slice = &self.requests[start..end];
        let epoch = self.epoch;
        let namespace = &self.namespace;
        let operator = &self.operator;
        // Verify each request and pre-compute the operator countersignature in one parallel
        // pass. Any pre-computed signature for a rejected payment is dropped and never stored
        // or counted.
        let slots: Vec<Mutex<Option<_>>> = (0..req_slice.len()).map(|_| Mutex::new(None)).collect();
        pool.execute(req_slice.len(), |idx| {
            let result = req_slice[idx].as_ref().and_then(|request| {
                let verified = request.verify::<Sha256>(namespace, epoch).ok()?;
                let pre_ack = (request.epoch == epoch).then(|| {
                    let state = SenderState {
                        epoch,
                        account: request.account.clone(),
                        payments: request.payments,
                        previous: request.previous,
                    };
                    let ack = state.acknowledge(operator, namespace);
                    (state, ack)
                });
                Some((verified, pre_ack))
            });
            *slots[idx].lock().expect("slot lock") = result;
        });
        let verified_list: Vec<_> = slots
            .into_iter()
            .map(|slot| slot.into_inner().expect("slot inner"))
            .collect();

        let mut decisions = Vec::with_capacity(payments.len());
        let mut verified_iter = verified_list.into_iter();
        for (offset, payment) in payments.iter().enumerate() {
            let Some(request) = req_slice.get(offset) else {
                decisions.push(Decision::Rejected(Reason::Malformed));
                continue;
            };
            self.cursor += 1;
            let has_request = request.is_some();
            let verified_pair = verified_iter.next().flatten();
            let counters = &mut self.counters;
            let decision = self.admission.admit_with(payment, || {
                if !has_request {
                    true
                } else {
                    counters.requests_verified += 1;
                    verified_pair.is_some()
                }
            });
            if decision != Decision::Accepted {
                decisions.push(decision);
                continue;
            }
            let (verified, pre_ack) = match verified_pair {
                Some(pair) => pair,
                None => {
                    self.counters.faults += 1;
                    decisions.push(Decision::Rejected(Reason::Malformed));
                    continue;
                }
            };
            let latest = self.latest.get(&payment.payer);
            let admitted = verified
                .admit::<Sha256>(
                    latest.map(|latest| (&latest.state, &latest.payments)),
                    self.previous
                        .get(&payment.payer)
                        .unwrap_or(&self.empty_root),
                )
                .ok();
            let Some(Admitted::New {
                state,
                payments: pmap,
                signature,
            }) = admitted
            else {
                self.counters.faults += 1;
                decisions.push(Decision::Rejected(Reason::Malformed));
                continue;
            };
            let acknowledgement = match pre_ack {
                Some((pre_state, ack)) if pre_state == state => ack,
                _ => state.acknowledge(&self.operator, &self.namespace),
            };
            self.counters.states_acknowledged += 1;
            self.latest.insert(
                payment.payer,
                Latest {
                    state,
                    payments: pmap,
                    signature,
                    acknowledgement: Some(acknowledgement),
                },
            );
            self.pending += 1;
            decisions.push(decision);
        }

        decisions
    }

    fn pending(&self) -> usize {
        self.pending
    }

    /// The operator assembles and signs the close of the open epoch.
    fn close(&mut self) -> Option<Artifact> {
        if self.pending == 0 {
            return None;
        }
        let latest = std::mem::take(&mut self.latest);
        self.previous = latest
            .iter()
            .map(|(payer, latest)| (*payer, latest.state.payments))
            .collect();
        let rows: Vec<Row<PublicKey, u64>> = latest
            .into_iter()
            .map(|(payer, latest)| Row {
                account: self.accounts[payer as usize].clone(),
                payments: latest.payments,
                signature: latest.signature,
            })
            .collect();
        let entries = rows.iter().map(|row| row.payments.iter().len()).sum();
        let (close, flows) = match &self.parallel {
            Some(parallel) => SignedClose::assemble::<Sha256, _>(
                &self.operator,
                &self.namespace,
                &empty_queue(self.epoch),
                rows,
                Vec::<Withdrawal<PublicKey, u64>>::new(),
                0,
                0,
                parallel,
            ),
            None => SignedClose::assemble::<Sha256, _>(
                &self.operator,
                &self.namespace,
                &empty_queue(self.epoch),
                rows,
                Vec::<Withdrawal<PublicKey, u64>>::new(),
                0,
                0,
                &Sequential,
            ),
        }
        .expect("rows come from admitted states");
        let encoded_len = close.encode_size();
        self.held = Some((close, flows));
        self.epoch += 1;
        self.pending = 0;
        Some(Artifact::Held {
            entries,
            encoded_len,
        })
    }

    /// The validator checks the close against the last checkpoint. Balances are then settled
    /// with `Flow::settle` on a plain vector, standing in for the QMDB settle and apply steps.
    fn apply(&mut self, artifact: &Artifact) -> Result<(), ApplyError> {
        if !matches!(artifact, Artifact::Held { .. }) {
            return Err(ApplyError::WrongArtifact);
        }
        let (close, flows) = self.held.take().ok_or(ApplyError::WrongArtifact)?;
        let epoch = close.epoch();
        // `Close::check` consumes the close and keeps its matrix private, so the matrix the next
        // check needs is rebuilt here. A validator using `Checked::settle` gets it from QMDB.
        let matrix = match &self.parallel {
            Some(parallel) => {
                let matrix = close.matrix::<Sha256>(parallel);
                close
                    .check::<Sha256>(
                        &self.namespace,
                        &self.operator_public,
                        &self.checkpoint,
                        &empty_queue(epoch),
                        parallel,
                    )
                    .map_err(|_| ApplyError::Malformed)?;
                matrix
            }
            None => {
                let matrix = close.matrix::<Sha256>(&Sequential);
                close
                    .check::<Sha256>(
                        &self.namespace,
                        &self.operator_public,
                        &self.checkpoint,
                        &empty_queue(epoch),
                        &Sequential,
                    )
                    .map_err(|_| ApplyError::Malformed)?;
                matrix
            }
        };
        self.counters.closes_checked += 1;

        let mut updates = Vec::with_capacity(flows.len());
        for (account, flow) in &flows {
            let position = *self.index.get(account).ok_or(ApplyError::Malformed)?;
            let settled = flow
                .settle(self.settled[position as usize])
                .map_err(|_| ApplyError::Overdraft(position))?;
            updates.push((position as usize, settled.balance));
        }
        for (position, balance) in updates {
            self.settled[position] = balance;
        }
        self.checkpoint = Checkpoint {
            summary: Summary {
                epoch,
                matrix: matrix.root(),
                ..self.checkpoint.summary
            },
            matrix,
        };
        Ok(())
    }

    fn admitted_balances(&self) -> &[u64] {
        self.admission.balances()
    }

    fn settled_balances(&self) -> &[u64] {
        &self.settled
    }

    fn reset(&mut self) {
        self.admission = Admission::new(&self.scenario);
        self.settled = self.admission.balances().to_vec();
        self.cursor = 0;
        self.epoch = FIRST_EPOCH;
        self.latest.clear();
        self.previous.clear();
        self.pending = 0;
        self.held = None;
        self.checkpoint = genesis();
        self.counters = Counters::default();
    }
}

#[cfg(test)]
mod tests;
