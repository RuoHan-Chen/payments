use crate::{
    audit::{close_message, AuditAttempt, AuditRecord},
    challenge::{simulate_omission_challenge, OmissionReport},
    committee::{CommitteeAttestation, RemoteCommittee, ValidatorCommittee},
    da::{encode_close, ClearingContext, CloseBundleBody, DaCloseBundle, DaStore},
    display_hex,
    journal::{Accepted, Config, Event, Journal, Quote},
    merkle,
    registry::{key, key_bytes, Registry},
    settlement::{AuditSink, Claims, CloseHistory, PayerEscrow, PublishedClose, SettlementAdapter},
    validator::{challenge_evidence, ChallengeRequest},
    x402::{self, Authorization, PaymentResponse, QuoteDetails, ReceiptDetails, Requirements},
    Address, Error, Hash, Manifest, Payout, Result,
};
use commonware_clearing::bajillion::{Receipt, Row};
use commonware_codec::{Copying, Decode, Encode};
use commonware_cryptography::{
    ed25519::{PrivateKey, PublicKey},
    sha256::Digest,
    Sha256, Signer,
};
use payments_client::{Namespace, FIRST_EPOCH};
use payments_commonware::approval::{
    admit_and_countersign, assemble_close, check_close, genesis_checkpoint, request_matches,
    verify_request, Approved, CloseCheckpoint, Map, SenderState, SignedClose, SignedRequest,
};
use payments_engine::live::{
    sender_lane, LiveEngine, LiveEngineConfig, LiveError, PaymentRequest, Recovery, WalRecord,
};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256 as Hash256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub type PaymentReceipt = Receipt<PublicKey, PublicKey, Digest, u64>;
const QUOTE_LIFETIME: u64 = 60;
const STATE_REFRESH_TTL: Duration = Duration::from_secs(5);
const APPROVAL_WINDOW: usize = 512;
pub const DEFAULT_ENGINE_LANES: usize = 4;

pub(crate) enum Admission {
    Replay(Box<Accepted>),
    Pending(tokio::sync::watch::Receiver<bool>),
    Reserved(Box<Reservation>),
}

pub(crate) struct Reservation {
    request: PaymentRequest,
    engine: Arc<LiveEngine>,
    record: Accepted,
    started: Instant,
}

struct Pending {
    agent: String,
    quote_id: String,
    amount: u64,
    fingerprint: Hash,
    done: tokio::sync::watch::Sender<bool>,
}

impl Reservation {
    pub(crate) fn dispatch(self) -> (String, Instant, Result<(Arc<Approved>, Accepted)>) {
        let Self {
            request,
            engine,
            record,
            started,
        } = self;
        let id = record.key.clone();
        let epoch = request.epoch;
        let result = engine
            .admit(request, move |approved, receipt| {
                let record = with_receipt(record, epoch, approved, receipt)
                    .map_err(|_| LiveError::Receipt)?;
                serde_json::to_value(record).map_err(|_| LiveError::Receipt)
            })
            .map_err(lane_error)
            .and_then(|result| Ok((result.approved, serde_json::from_value(result.metadata)?)));
        (id, started, result)
    }
}

pub(crate) struct ForcedExitPoll {
    pub(crate) epoch: u64,
    pub(crate) settlement: Arc<dyn SettlementAdapter>,
    pub(crate) payers: BTreeSet<Address>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Open,
    Frozen,
    Validated,
    Submitted,
    Committed,
}

enum CloseError {
    Retryable(Error),
    Fatal(Error),
}

impl From<Error> for CloseError {
    fn from(error: Error) -> Self {
        Self::Fatal(error)
    }
}

pub struct Coordinator {
    journal: Journal,
    da: DaStore,
    da_hashes: BTreeMap<u64, Hash>,
    previous_close: Option<String>,
    namespace_bytes: Vec<u8>,
    config: Config,
    operator: PrivateKey,
    quote_mac_key: Hash,
    namespace: Namespace,
    settlement: Arc<dyn SettlementAdapter>,
    cached_unallocated_escrow: Option<u64>,
    payer_escrow: BTreeMap<Address, PayerEscrow>,
    escrow_revision: u64,
    state_refreshed_at: Option<Instant>,
    forced_exit_timing: Option<(u64, u64)>,
    escrow_halted: bool,
    open_epoch_accrued: u128,
    audit: Arc<dyn AuditSink>,
    audit_attempt: Option<AuditAttempt>,
    audit_records: BTreeMap<u64, AuditRecord>,
    committee: Option<ValidatorCommittee>,
    remote_committee: Option<Arc<RemoteCommittee>>,
    committee_records: BTreeMap<u64, CommitteeAttestation>,
    epoch: u64,
    phase: Phase,
    checkpoint: CloseCheckpoint,
    pending_checkpoint: Option<CloseCheckpoint>,
    manifest: Option<Manifest>,
    history: CloseHistory,
    claims: Claims,
    legacy_quotes: BTreeMap<String, Quote>,
    used_quotes: BTreeSet<String>,
    accepted: BTreeMap<String, Accepted>,
    last_paid_key: Option<String>,
    senders: BTreeMap<PublicKey, Arc<Approved>>,
    engine: Option<Arc<LiveEngine>>,
    pending: BTreeMap<String, Pending>,
    reserved: u128,
    admission_failed: bool,
    frozen_rows: Option<Vec<Row<PublicKey, u64>>>,
    spent: BTreeMap<String, u64>,
    matrix: BTreeMap<(String, String), (u64, u64)>,
    recent_crawls: VecDeque<Value>,
    approval_latency: Duration,
    measured_approvals: u64,
    approval_samples: VecDeque<f64>,
    close_latencies: BTreeMap<u64, f64>,
    claim_latencies: BTreeMap<(u64, Address), f64>,
    last_claim_ms: Option<f64>,
    last_batch_claim_ms: Option<f64>,
    settled_crawls: u64,
}

impl Coordinator {
    pub fn open(
        path: &Path,
        registry: Registry,
        operator: PrivateKey,
        namespace: &[u8],
        settlement: Arc<dyn SettlementAdapter>,
        audit: Arc<dyn AuditSink>,
    ) -> Result<Self> {
        Self::open_with_engine(
            path,
            registry,
            operator,
            namespace,
            settlement,
            audit,
            DEFAULT_ENGINE_LANES,
            path.with_extension("lanes"),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_with_engine(
        path: &Path,
        registry: Registry,
        operator: PrivateKey,
        namespace: &[u8],
        settlement: Arc<dyn SettlementAdapter>,
        audit: Arc<dyn AuditSink>,
        lanes: usize,
        wal_dir: PathBuf,
    ) -> Result<Self> {
        registry.validate()?;
        if namespace.is_empty() || namespace == payments_client::NAMESPACE_BYTES {
            return Err(Error::Invalid("use a dedicated gateway namespace"));
        }
        if operator.public_key()
            == PrivateKey::from_seed(payments_client::OPERATOR_SEED).public_key()
        {
            return Err(Error::Invalid("the benchmark operator key is not allowed"));
        }
        let (journal, events) = Journal::open(path)?;
        let mut wal_initialized = false;
        let mut has_sharded_cutoff = false;
        for event in &events {
            match event {
                Event::EngineWalInitialized { lanes: saved_lanes } => {
                    if wal_initialized || *saved_lanes != lanes {
                        return Err(Error::Conflict(
                            "journal WAL lane layout does not match configuration",
                        ));
                    }
                    wal_initialized = true;
                }
                Event::Frozen {
                    lane_cutoff: Some(_),
                    ..
                } => has_sharded_cutoff = true,
                _ => {}
            }
        }
        let recovery = LiveEngine::recover(LiveEngineConfig {
            operator: operator.clone(),
            namespace: namespace.to_vec(),
            lanes,
            wal_dir,
            require_existing_wal: wal_initialized || has_sharded_cutoff,
        })?;
        let mut wal_epochs = BTreeMap::<u64, Vec<(usize, &WalRecord)>>::new();
        for (lane, records) in recovery.records.iter().enumerate() {
            for record in records {
                wal_epochs
                    .entry(record.epoch)
                    .or_default()
                    .push((lane, record));
            }
        }
        let network = settlement.network_info();
        let quote_mac_key = Hash256::new()
            .chain_update(b"bajillion-quote-mac-v1")
            .chain_update(operator.encode())
            .chain_update(digest(namespace))
            .chain_update(network.chain_id.to_be_bytes())
            .chain_update(network.escrow)
            .finalize()
            .into();
        let config = Config {
            registry,
            operator: key_bytes(&operator.public_key()),
            namespace_hash: digest(namespace),
            chain_id: network.chain_id,
            escrow: network.escrow,
            token_asset: network.token.map(|_| network.asset.clone()),
        };
        let mut this = Self {
            journal,
            da: DaStore::alongside(path),
            da_hashes: BTreeMap::new(),
            previous_close: None,
            namespace_bytes: namespace.to_vec(),
            config,
            operator,
            quote_mac_key,
            namespace: Namespace::new(namespace),
            settlement,
            cached_unallocated_escrow: None,
            payer_escrow: BTreeMap::new(),
            escrow_revision: 0,
            state_refreshed_at: None,
            forced_exit_timing: None,
            escrow_halted: false,
            open_epoch_accrued: 0,
            audit,
            audit_attempt: None,
            audit_records: BTreeMap::new(),
            committee: None,
            remote_committee: None,
            committee_records: BTreeMap::new(),
            epoch: FIRST_EPOCH,
            phase: Phase::Open,
            checkpoint: genesis_checkpoint(),
            pending_checkpoint: None,
            manifest: None,
            history: BTreeMap::new(),
            claims: BTreeMap::new(),
            legacy_quotes: BTreeMap::new(),
            used_quotes: BTreeSet::new(),
            accepted: BTreeMap::new(),
            last_paid_key: None,
            senders: BTreeMap::new(),
            engine: None,
            pending: BTreeMap::new(),
            reserved: 0,
            admission_failed: false,
            frozen_rows: None,
            spent: BTreeMap::new(),
            matrix: BTreeMap::new(),
            recent_crawls: VecDeque::new(),
            approval_latency: Duration::ZERO,
            measured_approvals: 0,
            approval_samples: VecDeque::with_capacity(APPROVAL_WINDOW),
            close_latencies: BTreeMap::new(),
            claim_latencies: BTreeMap::new(),
            last_claim_ms: None,
            last_batch_claim_ms: None,
            settled_crawls: 0,
        };
        if events.is_empty() {
            if !wal_epochs.is_empty() {
                return Err(Error::Conflict("lane WAL exists without epoch journal"));
            }
            this.journal.append(&Event::Open {
                epoch: this.epoch,
                config: this.config.clone(),
            })?;
        } else {
            let legacy_paid_quotes: BTreeSet<String> =
                events
                    .iter()
                    .filter_map(|event| match event {
                        Event::Accepted(record) => Some(record.quote_id.as_str()),
                        _ => None,
                    })
                    .chain(recovery.records.iter().flatten().filter_map(|record| {
                        record.metadata.get("quote_id").and_then(Value::as_str)
                    }))
                    .map(str::to_owned)
                    .collect();
            let mut events = events.into_iter();
            if !matches!(events.next(), Some(Event::Open { epoch: FIRST_EPOCH, config }) if this.matches_journal_config(&config))
            {
                return Err(Error::Conflict(
                    "journal configuration does not match registry, operator, namespace or chain",
                ));
            }
            for event in events {
                if let Event::Quoted(quote) = &event {
                    if !legacy_paid_quotes.contains(&quote.accepted.extra.quote_id) {
                        continue;
                    }
                }
                if let Event::Frozen { epoch, lane_cutoff } = &event {
                    if let Some(cutoff) = lane_cutoff {
                        recovery.validate_cutoff(*epoch, cutoff)?;
                        this.replay_wal(wal_epochs.remove(epoch), &recovery)?;
                    } else if wal_epochs.contains_key(epoch) {
                        return Err(Error::Conflict("lane WAL records without a frozen cutoff"));
                    }
                }
                this.replay(event)?;
            }
            if matches!(this.phase, Phase::Open) {
                this.replay_wal(wal_epochs.remove(&this.epoch), &recovery)?;
            }
            this.legacy_quotes.clear();
            if !wal_epochs.is_empty() {
                return Err(Error::Conflict(
                    "lane WAL contains records outside journal epochs",
                ));
            }
            this.settlement
                .restore_from_journal(&this.history, &this.claims)?;
            if matches!(this.phase, Phase::Committed) {
                this.open_next()?;
            }
        }
        if !wal_initialized {
            this.journal
                .append(&Event::EngineWalInitialized { lanes })?;
        }
        this.engine = Some(Arc::new(recovery.start(
            this.epoch,
            !matches!(this.phase, Phase::Open),
            this.senders.clone(),
        )?));
        Ok(this)
    }

    fn replay_wal(
        &mut self,
        records: Option<Vec<(usize, &WalRecord)>>,
        recovery: &Recovery,
    ) -> Result<()> {
        for (lane, wal) in records.into_iter().flatten() {
            let record: Accepted = serde_json::from_value(wal.metadata.clone())?;
            let payer = self
                .registry()
                .agents
                .get(&record.agent)
                .ok_or(Error::NotFound("agent"))?;
            if sender_lane(&key(&payer.public_key)?, recovery.records.len()) != lane {
                return Err(Error::Conflict(
                    "WAL record belongs to a different sender lane",
                ));
            }
            let quote = record
                .quote
                .as_deref()
                .or_else(|| self.legacy_quotes.get(&record.quote_id))
                .ok_or(Error::Conflict("WAL quote missing"))?;
            if quote.accepted.extra.quote_id != record.quote_id
                || quote.accepted.extra.epoch != self.epoch
                || quote.accepted.extra.publisher_id != record.publisher
                || quote.accepted.amount != record.amount.to_string()
            {
                return Err(Error::Conflict("WAL record does not match quote"));
            }
            let approved = self.approve(
                &record.agent,
                &record.publisher,
                record.amount,
                &record.request_b64,
            )?;
            let payee = key(&self.registry().publishers[&record.publisher].public_key)?;
            let receipt = Receipt::issue::<Sha256>(
                &approved.state,
                &approved.signature,
                &approved.acknowledgement,
                &approved.payments,
                [payee],
            )
            .and_then(|mut receipts| receipts.pop())
            .ok_or(Error::Conflict("could not recover WAL receipt"))?;
            let rebuilt = with_receipt(record.clone(), self.epoch, &approved, &receipt)?;
            if rebuilt.receipt_b64 != record.receipt_b64
                || rebuilt.payment_response != record.payment_response
                || receipt.encode().as_ref() != wal.receipt
                || approved.acknowledgement.encode().as_ref() != wal.acknowledgement
            {
                return Err(Error::Conflict(
                    "WAL receipt does not match recovered approval",
                ));
            }
            if !matches!(self.phase, Phase::Open)
                || self.accepted.contains_key(&record.key)
                || self.used_quotes.contains(&record.quote_id)
            {
                return Err(Error::Conflict("invalid WAL acceptance transition"));
            }
            let accrued = self
                .open_epoch_accrued
                .checked_add(u128::from(record.amount))
                .ok_or(Error::Conflict("open epoch accrual overflow"))?;
            self.record(record, Arc::new(approved), accrued, None);
        }
        Ok(())
    }

    pub fn registry(&self) -> &Registry {
        &self.config.registry
    }

    pub fn clearing_context(&self) -> ClearingContext {
        ClearingContext {
            chain_id: self.config.chain_id,
            escrow_address: self.config.escrow,
            operator: self.config.operator,
            namespace: x402::base64(&self.namespace_bytes),
            registry_snapshot: self.registry().clone(),
            token_asset: self.config.token_asset.clone(),
        }
    }

    pub fn da_bundle(&self, epoch: u64) -> Result<DaCloseBundle> {
        let hash = self
            .da_hashes
            .get(&epoch)
            .ok_or(Error::NotFound("DA bundle"))?;
        if !self.history.contains_key(&epoch) {
            return Err(Error::NotFound("DA bundle"));
        }
        self.da.get(*hash)
    }

    pub fn da_bundle_by_hash(&self, hash: Hash) -> Result<DaCloseBundle> {
        if !self
            .da_hashes
            .iter()
            .any(|(epoch, &stored)| stored == hash && self.history.contains_key(epoch))
        {
            return Err(Error::NotFound("DA bundle"));
        }
        self.da.get(hash)
    }

    fn matches_journal_config(&self, saved: &Config) -> bool {
        if saved == &self.config {
            return true;
        }
        if self.settlement.is_mock() {
            let mut saved = saved.clone();
            for (id, agent) in &mut saved.registry.agents {
                if agent.payer_address == [0; 20] {
                    if let Some(configured) = self.registry().agents.get(id) {
                        agent.payer_address = configured.payer_address;
                    }
                }
            }
            return saved == self.config;
        }
        false
    }

    pub(crate) fn swarm_capacity(&self) -> u64 {
        if self.escrow_halted || !matches!(self.phase, Phase::Open) {
            return 0;
        }
        self.cached_unallocated_escrow
            .unwrap_or_default()
            .saturating_sub(u64::try_from(self.open_epoch_accrued).unwrap_or(u64::MAX))
    }

    fn payer_capacity(&self, agent: &str) -> Result<u64> {
        let payer = self
            .registry()
            .agents
            .get(agent)
            .ok_or(Error::NotFound("agent"))?;
        let funding = self
            .payer_escrow
            .get(&payer.payer_address)
            .ok_or(Error::Conflict(
                "payer escrow unavailable; refresh and retry",
            ))?;
        if funding.forced_at != 0 {
            return Err(Error::Conflict("payer has a forced withdrawal pending"));
        }
        Ok(funding
            .balance
            .saturating_sub(funding.soft_amount)
            .saturating_sub(self.payer_open_spend(agent)?))
    }

    fn payer_open_spend(&self, agent: &str) -> Result<u64> {
        checked_total(
            self.matrix
                .iter()
                .filter(|((id, _), _)| id == agent)
                .map(|(_, (_, amount))| *amount),
        )
        .map(|spend| u64::try_from(spend).unwrap_or(u64::MAX))
    }

    pub(crate) async fn soft_withdraw_amount(&self, agent: &str, requested: u64) -> Result<u64> {
        let payer = self
            .registry()
            .agents
            .get(agent)
            .ok_or(Error::NotFound("agent"))?;
        let funding = self
            .settlement
            .payer_escrow(payer.payer_address)
            .await?
            .ok_or(Error::Conflict(
                "payer escrow unavailable; refresh and retry",
            ))?;
        let amount = requested.min(
            funding
                .balance
                .saturating_sub(self.payer_open_spend(agent)?),
        );
        if amount == 0 {
            return Err(Error::Conflict(
                "no available payer escrow for soft withdrawal",
            ));
        }
        Ok(amount)
    }

    pub(crate) fn swarm_payer_capacity(&self, agent: &str) -> u64 {
        self.payer_capacity(agent).unwrap_or_default().min(
            self.registry().agents.get(agent).map_or(0, |payer| {
                payer.budget_tinybars - self.spent.get(agent).copied().unwrap_or_default()
            }),
        )
    }

    pub(crate) fn public_crawl_capacity(&self, id: &str) -> Result<u64> {
        let agent = self
            .registry()
            .agents
            .get(id)
            .ok_or(Error::NotFound("agent"))?;
        let spent = self.spent.get(id).copied().unwrap_or_default();
        let budget = (agent.budget_tinybars / 2).saturating_sub(spent);
        if self.settlement.is_mock() || budget == 0 {
            return Ok(budget);
        }
        let funding = self
            .payer_escrow
            .get(&agent.payer_address)
            .ok_or(Error::Conflict(
                "payer escrow unavailable; refresh and retry",
            ))?;
        let open_spend = self.payer_open_spend(id)?;
        // The journal includes settled debits that are no longer in the escrow balance.
        let funded = u128::from(funding.balance) + u128::from(spent.saturating_sub(open_spend));
        let reserve = funded.div_ceil(2) as u64;
        if funding.forced_at != 0 {
            return Ok(0);
        }
        Ok(budget.min(
            funding
                .balance
                .saturating_sub(funding.soft_amount)
                .saturating_sub(open_spend)
                .saturating_sub(reserve),
        ))
    }

    pub fn with_committee(mut self, committee: ValidatorCommittee) -> Self {
        self.committee = Some(committee);
        self
    }

    pub fn with_remote_committee(mut self, committee: RemoteCommittee) -> Self {
        self.remote_committee = Some(Arc::new(committee));
        self
    }

    pub(crate) fn remote_committee(&self) -> Option<Arc<RemoteCommittee>> {
        self.remote_committee.clone()
    }

    pub async fn attest_challenge(
        &self,
        epoch: u64,
        receipt: String,
    ) -> Result<(OmissionReport, CommitteeAttestation)> {
        let committee = self
            .remote_committee
            .as_ref()
            .ok_or(Error::Conflict("remote validators are not configured"))?;
        let request = ChallengeRequest {
            da_bundle: self.da_bundle(epoch)?,
            claimed_epoch: epoch,
            receipt,
            simulated_omitted_close: None,
        };
        let (report, hash) = challenge_evidence(&request)?;
        Ok((report, committee.attest_challenge(&request, hash).await?))
    }

    pub fn simulate_omission(&self) -> Result<OmissionReport> {
        let accepted = self
            .last_paid_key
            .as_ref()
            .and_then(|key| self.accepted.get(key))
            .ok_or(Error::NotFound("paid receipt"))?;
        let bytes = x402::unbase64(&accepted.receipt_b64, x402::MAX_REQUEST)?;
        let receipt = PaymentReceipt::decode_cfg(Copying(&bytes), &())
            .map_err(|_| Error::Conflict("could not decode paid receipt for simulation"))?;
        let rows = if receipt.state.epoch == self.epoch {
            self.close_rows()
        } else {
            vec![]
        };
        simulate_omission_challenge(receipt, rows, &self.operator, &self.namespace)
    }
    pub fn operator_key(&self) -> PublicKey {
        self.operator.public_key()
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn sender_anchor(&self, payer: &PublicKey) -> (Option<(SenderState, Map)>, Digest) {
        let latest = self
            .senders
            .get(payer)
            .map(|p| (p.state.clone(), p.payments.clone()));
        let previous = self
            .checkpoint
            .matrix
            .payments_root(payer)
            .unwrap_or_else(|| Map::empty().root::<Sha256>());
        (latest, previous)
    }

    pub fn quote(&self, publisher: &str, page: &str) -> Result<Requirements> {
        if !matches!(self.phase, Phase::Open) {
            return Err(Error::Conflict("epoch admissions are frozen"));
        }
        let p = self
            .registry()
            .publishers
            .get(publisher)
            .ok_or(Error::NotFound("publisher"))?;
        let mut accepted = Requirements {
            scheme: x402::SCHEME.into(),
            network: x402::NETWORK.into(),
            asset: self.settlement.network_info().asset.clone(),
            amount: p.price_tinybars.to_string(),
            pay_to: display_hex(&p.payout),
            max_timeout_seconds: QUOTE_LIFETIME,
            extra: QuoteDetails {
                binding: x402::BINDING.into(),
                quote_id: String::new(),
                epoch: self.epoch,
                expires_at: now() + QUOTE_LIFETIME,
                publisher_id: publisher.into(),
            },
        };
        x402::seal_quote(&self.quote_mac_key, page, &mut accepted)?;
        Ok(accepted)
    }

    pub fn accept(
        &mut self,
        publisher: &str,
        page_path: &str,
        page_html: &str,
        auth: Authorization,
    ) -> Result<Accepted> {
        match self.reserve(publisher, page_path, page_html, auth)? {
            Admission::Replay(record) => Ok(*record),
            Admission::Pending(_) => Err(Error::Conflict("admission already pending")),
            Admission::Reserved(reservation) => {
                let (key, started, result) = reservation.dispatch();
                self.publish(&key, started, result)
            }
        }
    }

    pub(crate) fn reserve(
        &mut self,
        publisher: &str,
        page_path: &str,
        page_html: &str,
        auth: Authorization,
    ) -> Result<Admission> {
        let started = Instant::now();
        let payload = &auth.payload;
        if auth.x402_version != 2
            || payload.idempotency_key.is_empty()
            || payload.idempotency_key.len() > 128
        {
            return Err(Error::Invalid("bad x402 version or idempotency key"));
        }
        let fingerprint = digest(&serde_json::to_vec(&(publisher, page_path, &auth))?);
        if let Some(prior) = self.accepted.get(&payload.idempotency_key) {
            return if prior.fingerprint == fingerprint {
                Ok(Admission::Replay(Box::new(prior.clone())))
            } else {
                Err(Error::Conflict(
                    "idempotency key was already used for a different request",
                ))
            };
        }
        if let Some(prior) = self.pending.get(&payload.idempotency_key) {
            return if prior.fingerprint == fingerprint {
                Ok(Admission::Pending(prior.done.subscribe()))
            } else {
                Err(Error::Conflict(
                    "idempotency key was already used for a different request",
                ))
            };
        }
        if self.admission_failed {
            return Err(Error::Conflict(
                "payment storage failed; restart and recover",
            ));
        }
        if self.escrow_halted {
            return Err(Error::Conflict("escrow is halted"));
        }
        if !matches!(self.phase, Phase::Open) {
            return Err(Error::Conflict("epoch admissions are frozen"));
        }
        if publisher != auth.accepted.extra.publisher_id
            || self.epoch != auth.accepted.extra.epoch
            || self.used_quotes.contains(&payload.quote_id)
            || self
                .pending
                .values()
                .any(|p| p.quote_id == payload.quote_id)
        {
            return Err(Error::Invalid(
                "quote does not match the page or is expired or used",
            ));
        }
        x402::verify_quote(
            &self.quote_mac_key,
            page_path,
            &auth.accepted,
            &payload.quote_id,
            now(),
        )?;
        let (publisher_info, amount) = self
            .registry()
            .publishers
            .get(publisher)
            .map(|p| (p, p.price_tinybars))
            .ok_or(Error::NotFound("publisher"))?;
        let cap = self.cached_unallocated_escrow.ok_or(Error::Conflict(
            "escrow capacity unavailable; refresh and retry",
        ))?;
        self.open_epoch_accrued
            .checked_add(self.reserved)
            .ok_or(Error::Conflict("open epoch accrual overflow"))?
            .checked_add(u128::from(amount))
            .filter(|&total| total <= u128::from(cap))
            .ok_or(Error::Conflict("insufficient unallocated escrow"))?;
        if amount > self.payer_capacity(&payload.agent_id)? {
            return Err(Error::Conflict("insufficient payer escrow"));
        }
        let agent = self
            .registry()
            .agents
            .get(&payload.agent_id)
            .ok_or(Error::NotFound("agent"))?;
        let spent = self
            .spent
            .get(&payload.agent_id)
            .copied()
            .unwrap_or_default();
        if amount == 0 || amount > agent.budget_tinybars - spent {
            return Err(Error::Conflict("agent budget exhausted"));
        }
        if let Some(pending) = self.pending.values().find(|p| p.agent == payload.agent_id) {
            return Ok(Admission::Pending(pending.done.subscribe()));
        }
        let payer = key(&agent.public_key)?;
        let request = PaymentRequest {
            epoch: self.epoch,
            previous: self
                .checkpoint
                .matrix
                .payments_root(&payer)
                .unwrap_or_else(|| Map::empty().root::<Sha256>()),
            payer,
            payee: key(&publisher_info.public_key)?,
            amount,
            signed: x402::unbase64(&payload.request_b64, x402::MAX_REQUEST)?,
        };
        let record = Accepted {
            key: payload.idempotency_key.clone(),
            quote_id: payload.quote_id.clone(),
            quote: Some(Box::new(Quote {
                accepted: auth.accepted.clone(),
                page: page_path.into(),
            })),
            fingerprint,
            agent: payload.agent_id.clone(),
            publisher: publisher.into(),
            amount,
            request_b64: payload.request_b64.clone(),
            receipt_b64: String::new(),
            payment_response: String::new(),
            page: page_html.into(),
        };
        let engine = self
            .engine
            .clone()
            .ok_or(Error::Conflict("live engine unavailable"))?;
        self.pending.insert(
            record.key.clone(),
            Pending {
                agent: record.agent.clone(),
                quote_id: record.quote_id.clone(),
                amount,
                fingerprint,
                done: tokio::sync::watch::channel(false).0,
            },
        );
        self.reserved += u128::from(amount);
        Ok(Admission::Reserved(Box::new(Reservation {
            engine,
            record,
            request,
            started,
        })))
    }

    pub(crate) fn publish(
        &mut self,
        key: &str,
        started: Instant,
        result: Result<(Arc<Approved>, Accepted)>,
    ) -> Result<Accepted> {
        let pending = self
            .pending
            .remove(key)
            .ok_or(Error::Conflict("missing payment reservation"))?;
        self.reserved -= u128::from(pending.amount);
        if matches!(&result, Err(Error::Io(_) | Error::Json(_))) {
            self.admission_failed = true;
        }
        let result = result.map(|(approved, record)| {
            let elapsed = started.elapsed();
            let approval_ms = elapsed.as_secs_f64() * 1_000.0;
            self.approval_latency += elapsed;
            self.measured_approvals += 1;
            if self.approval_samples.len() == APPROVAL_WINDOW {
                self.approval_samples.pop_front();
            }
            self.approval_samples.push_back(approval_ms);
            self.record(
                record.clone(),
                approved,
                self.open_epoch_accrued + u128::from(pending.amount),
                Some(approval_ms),
            );
            record
        });
        let _ = pending.done.send(true);
        result
    }

    fn approve(
        &self,
        agent: &str,
        publisher: &str,
        amount: u64,
        encoded: &str,
    ) -> Result<Approved> {
        let agent_info = self
            .registry()
            .agents
            .get(agent)
            .ok_or(Error::NotFound("agent"))?;
        let publisher = self
            .registry()
            .publishers
            .get(publisher)
            .ok_or(Error::NotFound("publisher"))?;
        let payer = key(&agent_info.public_key)?;
        let payee = key(&publisher.public_key)?;
        let spent = self.spent.get(agent).copied().unwrap_or_default();
        if amount == 0 || amount > agent_info.budget_tinybars - spent {
            return Err(Error::Conflict("agent budget exhausted"));
        }
        let bytes = x402::unbase64(encoded, x402::MAX_REQUEST)?;
        let req = SignedRequest::decode_cfg(Copying(&bytes), &1)
            .map_err(|_| Error::Invalid("invalid Commonware request"))?;
        if req.epoch != self.epoch || !request_matches(&req, &payer, &payee, amount) {
            return Err(Error::Invalid(
                "signed epoch, payer, publisher or amount does not match the quote",
            ));
        }
        let verified = verify_request(&req, &self.namespace, self.epoch)
            .ok_or(Error::Invalid("invalid sender signature"))?;
        let previous = self
            .checkpoint
            .matrix
            .payments_root(&payer)
            .unwrap_or_else(|| Map::empty().root::<Sha256>());
        let latest = self.senders.get(&payer).map(|a| (&a.state, &a.payments));
        admit_and_countersign(verified, latest, &previous, &self.operator, &self.namespace).ok_or(
            Error::Conflict("signed request is stale or already accepted"),
        )
    }

    fn record(
        &mut self,
        record: Accepted,
        approved: Arc<Approved>,
        accrued: u128,
        approval_ms: Option<f64>,
    ) {
        self.open_epoch_accrued = accrued;
        let legacy_quote = self.legacy_quotes.remove(&record.quote_id);
        if let (Some(quote), Ok(response)) = (
            record.quote.as_deref().or(legacy_quote.as_ref()),
            x402::decode::<PaymentResponse>(&record.payment_response),
        ) {
            if self.recent_crawls.len() == 10 {
                self.recent_crawls.pop_back();
            }
            let path = quote
                .page
                .split_once('?')
                .map_or(quote.page.as_str(), |(path, _)| path);
            self.recent_crawls.push_front(json!({
                "agentId":record.agent,"publisherId":record.publisher,"path":path,
                "paymentRequired":{"x402Version":2,"accepts":[quote.accepted]},
                "paymentResponse":response,
                "approval_ms":approval_ms,
                "lane":self.engine.as_ref().map(|engine| engine.lane_for(&approved.state.account)),
            }));
        }
        *self.spent.entry(record.agent.clone()).or_default() += record.amount;
        let cell = self
            .matrix
            .entry((record.agent.clone(), record.publisher.clone()))
            .or_default();
        cell.0 += 1;
        cell.1 += record.amount;
        self.senders
            .insert(approved.state.account.clone(), approved);
        self.used_quotes.insert(record.quote_id.clone());
        self.last_paid_key = Some(record.key.clone());
        self.accepted.insert(record.key.clone(), record);
    }

    fn freeze(&mut self) -> Result<()> {
        if !self.pending.is_empty() {
            return Err(Error::Conflict("payment reservations have not drained"));
        }
        let engine = self
            .engine
            .as_ref()
            .ok_or(Error::Conflict("live engine unavailable"))?;
        let frozen = engine.freeze_and_drain(self.epoch).map_err(lane_error)?;
        self.journal.append(&Event::Frozen {
            epoch: self.epoch,
            lane_cutoff: Some(frozen.cutoff),
        })?;
        self.frozen_rows = Some(frozen.rows);
        self.phase = Phase::Frozen;
        Ok(())
    }

    fn close_rows(&self) -> Vec<Row<PublicKey, u64>> {
        if let Some(rows) = &self.frozen_rows {
            return rows.clone();
        }
        self.senders
            .values()
            .map(|approved| Row {
                account: approved.state.account.clone(),
                payments: approved.payments.clone(),
                signature: approved.signature.clone(),
            })
            .collect()
    }

    fn signed_close(&self) -> Result<SignedClose> {
        Ok(assemble_close(
            self.epoch,
            self.close_rows(),
            &self.operator,
            &self.namespace,
        )
        .map_err(|_| Error::Conflict("Commonware close assembly failed"))?
        .close)
    }

    fn validate_close(
        &self,
        signed: &SignedClose,
        withdrawals: &[(Address, u64)],
    ) -> Result<(Manifest, CloseCheckpoint)> {
        let next = check_close(
            signed,
            &self.namespace,
            &self.operator_key(),
            &self.checkpoint,
        )
        .ok_or(Error::Conflict("Commonware close validation failed"))?;
        let (manifest, pairs) = project_close(
            signed,
            self.registry(),
            self.config.chain_id,
            self.config.escrow,
            next.summary.matrix.as_ref().try_into().unwrap(),
            withdrawals,
        )?;
        if pairs.len() != self.matrix.len()
            || self
                .matrix
                .iter()
                .any(|(pair, (_, amount))| pairs.get(pair) != Some(amount))
        {
            return Err(Error::Conflict(
                "signed close does not match the journaled payments",
            ));
        }
        Ok((manifest, next))
    }
}

type PaymentPairs = BTreeMap<(String, String), u64>;

pub(crate) fn project_close(
    signed: &SignedClose,
    registry: &Registry,
    chain_id: u64,
    escrow: Address,
    matrix_root: Hash,
    withdrawals: &[(Address, u64)],
) -> Result<(Manifest, PaymentPairs)> {
    let agents: BTreeMap<_, _> = registry
        .agents
        .iter()
        .map(|(id, a)| (a.public_key, id))
        .collect();
    let publishers: BTreeMap<_, _> = registry
        .publishers
        .iter()
        .map(|(id, p)| (p.public_key, (id, p.payout)))
        .collect();
    let mut totals = BTreeMap::<Address, u64>::new();
    let mut debits = BTreeMap::<Address, u64>::new();
    let mut pairs = BTreeMap::new();
    for row in signed.rows() {
        let agent = agents
            .get(&key_bytes(&row.account))
            .ok_or(Error::Conflict("unknown close payer"))?;
        for (key, amount) in row.payments.iter() {
            let debit = debits
                .entry(registry.agents[*agent].payer_address)
                .or_default();
            *debit = debit
                .checked_add(amount)
                .ok_or(Error::Conflict("payer debit overflow"))?;
            let (publisher, addr) = publishers
                .get(&key_bytes(key))
                .ok_or(Error::Conflict("unknown close payee"))?;
            let total = totals.entry(*addr).or_default();
            *total = total
                .checked_add(amount)
                .ok_or(Error::Conflict("publisher payout overflow"))?;
            pairs.insert(((*agent).clone(), (*publisher).clone()), amount);
        }
    }
    let payer_debits = checked_total(debits.values().copied())?;
    let total_payout = checked_total(totals.values().copied())?;
    if payer_debits != total_payout {
        return Err(Error::Conflict(
            "publisher credits do not equal payer debits",
        ));
    }
    let leaves: Vec<_> = totals
        .iter()
        .map(|(address, amount)| merkle::leaf(chain_id, escrow, signed.epoch(), *address, *amount))
        .collect();
    let (claim_root, proofs) = merkle::tree(&leaves).ok_or(Error::Conflict("empty close"))?;
    let payouts = totals
        .into_iter()
        .zip(proofs)
        .map(|((publisher, amount_tinybars), proof)| Payout {
            publisher,
            amount_tinybars,
            proof,
        })
        .collect();
    Ok((
        Manifest {
            epoch: signed.epoch(),
            matrix_root,
            claim_root,
            total_payout,
            active_pairs: pairs.len(),
            payouts,
            payer_debits: debits.into_iter().collect(),
            withdrawals: withdrawals.to_vec(),
        },
        pairs,
    ))
}

impl Coordinator {
    /// Returns None for an empty epoch, leaving its number available for the next real close.
    pub async fn close_epoch(&mut self) -> Result<Option<(Manifest, String)>> {
        let started = Instant::now();
        let result = self.try_close_epoch().await.map_err(|error| match error {
            CloseError::Retryable(error) | CloseError::Fatal(error) => error,
        })?;
        if let Some((manifest, _)) = &result {
            self.close_latencies
                .insert(manifest.epoch, started.elapsed().as_secs_f64() * 1_000.0);
        }
        Ok(result)
    }

    pub(crate) fn forced_exit_poll(&self) -> Option<ForcedExitPoll> {
        if self.open_epoch_accrued == 0 || self.escrow_halted || self.settlement.is_mock() {
            return None;
        }
        let payers = self
            .matrix
            .keys()
            .map(|(agent, _)| self.registry().agents[agent].payer_address)
            .collect();
        Some(ForcedExitPoll {
            epoch: self.epoch,
            settlement: Arc::clone(&self.settlement),
            payers,
        })
    }

    pub(crate) fn first_payment_exit_check(
        &self,
        auth: &Authorization,
    ) -> Option<(Arc<dyn SettlementAdapter>, Address)> {
        if self.settlement.is_mock()
            || self.accepted.contains_key(&auth.payload.idempotency_key)
            || self
                .matrix
                .keys()
                .any(|(agent, _)| agent == &auth.payload.agent_id)
        {
            return None;
        }
        let payer = self
            .registry()
            .agents
            .get(&auth.payload.agent_id)?
            .payer_address;
        Some((Arc::clone(&self.settlement), payer))
    }

    /// Closes the open epoch if it has payments, then pays every outstanding claim.
    pub(crate) async fn settle_due(&mut self) -> Result<()> {
        if self.escrow_halted {
            return Ok(());
        }
        self.close_epoch().await?;
        let unclaimed: Vec<u64> = self
            .history
            .iter()
            .filter(|(epoch, (manifest, _))| {
                manifest
                    .payouts
                    .iter()
                    .any(|p| !self.claims.contains_key(&(**epoch, p.publisher)))
            })
            .map(|(epoch, _)| *epoch)
            .collect();
        for epoch in unclaimed {
            self.claim(epoch, None).await?;
        }
        Ok(())
    }

    pub(crate) async fn close_for_forced_exit(&mut self, epoch: u64) -> Result<()> {
        if self.epoch == epoch && !self.escrow_halted {
            self.escrow_halted = self.settlement.escrow_halted().await?;
            if !self.escrow_halted {
                self.close_epoch().await?;
            }
        }
        Ok(())
    }

    async fn try_close_epoch(
        &mut self,
    ) -> std::result::Result<Option<(Manifest, String)>, CloseError> {
        if self.admission_failed {
            return Err(Error::Conflict("payment storage failed; restart and recover").into());
        }
        if matches!(self.phase, Phase::Committed) {
            self.open_next()?;
        }
        if matches!(self.phase, Phase::Open) {
            if self.senders.is_empty() {
                let _ = self.refresh_escrow_balance().await;
                return Ok(None);
            }
            self.freeze()?;
        }
        if matches!(self.phase, Phase::Frozen) {
            let payer_escrow = self
                .read_payer_escrow(0)
                .await
                .map_err(CloseError::Retryable)?;
            let signed = self.signed_close()?;
            let (mut manifest, next) = self.validate_close(&signed, &[])?;
            let debits: BTreeMap<_, _> = manifest.payer_debits.iter().copied().collect();
            manifest.withdrawals = payer_escrow
                .iter()
                .filter_map(|(&payer, funding)| {
                    let remaining = funding
                        .balance
                        .saturating_sub(*debits.get(&payer).unwrap_or(&0));
                    let amount = remaining.min(funding.soft_amount);
                    (amount != 0 && funding.forced_at == 0).then_some((payer, amount))
                })
                .collect();
            let bundle = DaCloseBundle::new(CloseBundleBody {
                context: self.clearing_context(),
                prev_epoch: self.checkpoint.summary.epoch,
                prev_matrix_root: self.checkpoint.summary.matrix.as_ref().try_into().unwrap(),
                previous_close: self.previous_close.clone(),
                close: encode_close(&signed),
                manifest: manifest.clone(),
            })?;
            let da_hash = self.da.put(&bundle)?;
            self.journal.append(&Event::Validated {
                manifest: manifest.clone(),
                da_hash: Some(da_hash),
            })?;
            self.da_hashes.insert(self.epoch, da_hash);
            self.manifest = Some(manifest);
            self.pending_checkpoint = Some(next);
            self.phase = Phase::Validated;
        }
        let manifest = self
            .manifest
            .clone()
            .ok_or(Error::Conflict("missing validated manifest"))?;
        let published = self
            .settlement
            .query_epoch_root(self.epoch)
            .await
            .map_err(CloseError::Retryable)?;
        let proof = if published.is_none() {
            self.committee_proof(&manifest).await?
        } else {
            vec![]
        };
        if published.is_none() || self.audit_attempt.is_some() {
            self.audit_close(&manifest).await?;
        }
        let hash = if let Some(close) = published {
            matches_published(&manifest, &close)?;
            if matches!(self.phase, Phase::Validated) {
                self.submitted(Some(close.tx_hash.clone()))?;
            }
            close.tx_hash
        } else {
            if matches!(self.phase, Phase::Validated) {
                self.submitted(None)?;
            }
            match self.settlement.publish_close(&manifest, &proof).await {
                Ok(hash) => hash,
                Err(error) => match self
                    .settlement
                    .query_epoch_root(self.epoch)
                    .await
                    .map_err(CloseError::Retryable)?
                {
                    Some(close) => {
                        matches_published(&manifest, &close)?;
                        close.tx_hash
                    }
                    None => {
                        let _ = self.refresh_escrow_balance().await;
                        return Err(CloseError::Retryable(error));
                    }
                },
            }
        };
        self.submitted(Some(hash.clone()))?;
        self.journal.append(&Event::RootCommitted {
            epoch: self.epoch,
            tx_hash: hash.clone(),
        })?;
        self.commit(hash.clone())?;
        self.open_next()?;
        let _ = self.refresh_escrow_balance().await;
        Ok(Some((manifest, hash)))
    }

    async fn committee_proof(
        &mut self,
        manifest: &Manifest,
    ) -> std::result::Result<Vec<u8>, CloseError> {
        let attestation = if let Some(committee) = &self.remote_committee {
            if self
                .committee_records
                .get(&self.epoch)
                .is_some_and(|saved| committee.accepts_attestation(saved))
            {
                None
            } else {
                let hash = self
                    .da_hashes
                    .get(&self.epoch)
                    .ok_or(CloseError::Retryable(Error::Conflict(
                        "pending close has no DA bundle for remote committee",
                    )))?;
                let bundle = self.da.get(*hash)?;
                if bundle.body.manifest != *manifest {
                    return Err(Error::Conflict("DA manifest does not match pending close").into());
                }
                Some(
                    committee
                        .attest_close(&bundle)
                        .await
                        .map_err(CloseError::Retryable)?,
                )
            }
        } else if let Some(committee) = self.committee.as_ref().filter(|committee| {
            !self
                .committee_records
                .get(&self.epoch)
                .is_some_and(|attestation| committee.accepts_attestation(attestation))
        }) {
            let signed = self.signed_close()?;
            Some(
                committee.attest_close(self.settlement.network_info(), manifest, || {
                    self.validate_close(&signed, &manifest.withdrawals)
                        .map(|(manifest, _)| manifest)
                })?,
            )
        } else {
            None
        };
        if let Some(attestation) = attestation {
            self.journal.append(&Event::CommitteeAttested {
                epoch: self.epoch,
                attestation: attestation.clone(),
            })?;
            self.committee_records.insert(self.epoch, attestation);
        }
        let Some(attestation) = self.committee_records.get(&self.epoch) else {
            return Ok(vec![]);
        };
        let proof = &attestation.verifier_proof_hex;
        hex::decode(proof.trim_start_matches("0x"))
            .map_err(|_| Error::Conflict("invalid journaled committee proof").into())
    }

    async fn audit_close(&mut self, manifest: &Manifest) -> std::result::Result<(), CloseError> {
        if self.audit_records.contains_key(&self.epoch) {
            return Ok(());
        }
        if self.audit_attempt.is_none() {
            let Some(attempt) = self.audit.prepare()? else {
                return Ok(());
            };
            self.journal.append(&Event::AuditPrepared {
                epoch: self.epoch,
                attempt: attempt.clone(),
            })?;
            self.audit_attempt = Some(attempt);
        }
        if self.pending_audit_topic_missing() {
            return Err(CloseError::Retryable(Error::Conflict(
                "pending audit requires its original HCS topic",
            )));
        }
        let attempt = self.audit_attempt.as_ref().unwrap();
        let message = close_message(
            manifest,
            self.settlement.network_info(),
            self.da_hashes.get(&self.epoch),
        );
        let record = self
            .audit
            .record_close(attempt, &message)
            .await
            .map_err(CloseError::Retryable)?;
        if !record.matches(attempt, &message) {
            return Err(CloseError::Retryable(Error::Conflict(
                "HCS evidence does not match validated close",
            )));
        }
        self.journal.append(&Event::Audited {
            epoch: self.epoch,
            record: record.clone(),
        })?;
        self.audit_records.insert(self.epoch, record);
        Ok(())
    }

    fn submitted(&mut self, tx_hash: Option<String>) -> Result<()> {
        self.journal.append(&Event::Submitted {
            epoch: self.epoch,
            tx_hash,
        })?;
        self.phase = Phase::Submitted;
        Ok(())
    }

    fn commit(&mut self, tx_hash: String) -> Result<()> {
        self.previous_close = Some(encode_close(&self.signed_close()?));
        let manifest = self
            .manifest
            .take()
            .ok_or(Error::Conflict("missing validated manifest"))?;
        self.checkpoint = self
            .pending_checkpoint
            .take()
            .ok_or(Error::Conflict("missing validated checkpoint"))?;
        self.history.insert(self.epoch, (manifest, tx_hash));
        self.settled_crawls += self.matrix.values().map(|(count, _)| count).sum::<u64>();
        self.phase = Phase::Committed;
        Ok(())
    }

    fn open_next(&mut self) -> Result<()> {
        let epoch = self
            .epoch
            .checked_add(1)
            .ok_or(Error::Conflict("epoch overflow"))?;
        self.journal.append(&Event::Open {
            epoch,
            config: self.config.clone(),
        })?;
        if let Some(engine) = &self.engine {
            engine.advance(epoch).map_err(lane_error)?;
        }
        self.reset(epoch);
        Ok(())
    }

    fn reset(&mut self, epoch: u64) {
        self.epoch = epoch;
        self.open_epoch_accrued = 0;
        self.cached_unallocated_escrow = None;
        self.payer_escrow.clear();
        self.invalidate_state_refresh();
        self.audit_attempt = None;
        self.phase = Phase::Open;
        self.senders.clear();
        self.frozen_rows = None;
        self.matrix.clear();
        self.legacy_quotes.clear();
        self.used_quotes.clear();
    }

    fn replay(&mut self, event: Event) -> Result<()> {
        match event {
            Event::EngineWalInitialized { .. } => {}
            Event::Open { epoch, config }
                if matches!(self.phase, Phase::Committed)
                    && self.epoch.checked_add(1) == Some(epoch)
                    && self.matches_journal_config(&config) =>
            {
                self.reset(epoch)
            }
            Event::Quoted(quote)
                if matches!(self.phase, Phase::Open)
                    && quote.accepted.extra.epoch == self.epoch =>
            {
                self.legacy_quotes
                    .insert(quote.accepted.extra.quote_id.clone(), quote);
            }
            Event::Accepted(record)
                if matches!(self.phase, Phase::Open)
                    && !self.accepted.contains_key(&record.key)
                    && !self.used_quotes.contains(&record.quote_id)
                    && self.legacy_quotes.contains_key(&record.quote_id) =>
            {
                let accrued = self
                    .open_epoch_accrued
                    .checked_add(u128::from(record.amount))
                    .ok_or(Error::Conflict("open epoch accrual overflow"))?;
                let approved = self.approve(
                    &record.agent,
                    &record.publisher,
                    record.amount,
                    &record.request_b64,
                )?;
                self.record(record, Arc::new(approved), accrued, None);
            }
            Event::Frozen { epoch, .. }
                if epoch == self.epoch && matches!(self.phase, Phase::Open) =>
            {
                self.phase = Phase::Frozen
            }
            Event::Validated {
                mut manifest,
                da_hash,
            } if matches!(self.phase, Phase::Frozen) => {
                let (rebuilt, next) =
                    self.validate_close(&self.signed_close()?, &manifest.withdrawals)?;
                if self.settlement.is_mock() && manifest.payer_debits.is_empty() {
                    manifest.payer_debits.clone_from(&rebuilt.payer_debits);
                }
                if manifest != rebuilt {
                    return Err(Error::Conflict(
                        "journaled manifest differs from recovered close",
                    ));
                }
                if let Some(hash) = da_hash {
                    self.da_hashes.insert(self.epoch, hash);
                }
                self.manifest = Some(manifest);
                self.pending_checkpoint = Some(next);
                self.phase = Phase::Validated;
            }
            Event::AuditPrepared { epoch, attempt }
                if epoch == self.epoch
                    && matches!(self.phase, Phase::Validated | Phase::Submitted)
                    && self.audit_attempt.is_none() =>
            {
                self.audit_attempt = Some(attempt);
            }
            Event::Audited { epoch, record }
                if epoch == self.epoch
                    && matches!(self.phase, Phase::Validated | Phase::Submitted)
                    && !self.audit_records.contains_key(&epoch)
                    && self
                        .audit_attempt
                        .as_ref()
                        .zip(self.manifest.as_ref())
                        .is_some_and(|(attempt, manifest)| {
                            record.matches(
                                attempt,
                                &close_message(
                                    manifest,
                                    self.settlement.network_info(),
                                    self.da_hashes.get(&epoch),
                                ),
                            )
                        }) =>
            {
                self.audit_records.insert(epoch, record);
            }
            Event::CommitteeAttested { epoch, attestation }
                if epoch == self.epoch
                    && matches!(self.phase, Phase::Validated | Phase::Submitted) =>
            {
                self.committee_records.insert(epoch, attestation);
            }
            Event::Submitted { epoch, .. }
                if epoch == self.epoch
                    && matches!(self.phase, Phase::Validated | Phase::Submitted) =>
            {
                self.phase = Phase::Submitted;
            }
            Event::RootCommitted { epoch, tx_hash }
                if epoch == self.epoch && matches!(self.phase, Phase::Submitted) =>
            {
                self.commit(tx_hash)?
            }
            Event::Paid {
                epoch,
                publisher,
                tx_hash,
            } if self
                .history
                .get(&epoch)
                .is_some_and(|(m, _)| m.payouts.iter().any(|p| p.publisher == publisher)) =>
            {
                self.claims.insert((epoch, publisher), tx_hash);
            }
            _ => return Err(Error::Conflict("invalid journal transition")),
        }
        Ok(())
    }

    fn pending_audit_topic_missing(&self) -> bool {
        !self.audit_records.contains_key(&self.epoch)
            && self
                .audit_attempt
                .as_ref()
                .is_some_and(|attempt| self.audit.topic_id() != Some(attempt.topic_id.as_str()))
    }

    pub async fn recover(&mut self) -> Result<()> {
        if self.pending_audit_topic_missing() {
            eprintln!(
                "Epoch {} remains frozen: pending audit requires its original HCS topic",
                self.epoch
            );
        } else if !matches!(self.phase, Phase::Open) {
            match self.try_close_epoch().await {
                Ok(_) => {}
                Err(CloseError::Retryable(error)) => {
                    eprintln!("Epoch {} remains frozen: {error}", self.epoch);
                }
                Err(CloseError::Fatal(error)) => return Err(error),
            }
        }
        let pending: Vec<_> = self
            .history
            .values()
            .flat_map(|(m, _)| m.payouts.iter().map(move |p| (m.epoch, p.publisher)))
            .filter(|entry| !self.claims.contains_key(entry))
            .collect();
        for (epoch, publisher) in pending {
            if let Some(hash) = self.settlement.query_claim(epoch, publisher).await? {
                self.paid(epoch, publisher, hash)?;
            }
        }
        let _ = self.refresh_escrow_balance().await;
        Ok(())
    }

    pub async fn claim(&mut self, epoch: u64, publisher: Option<&str>) -> Result<Vec<String>> {
        let started = Instant::now();
        let (manifest, _) = self
            .history
            .get(&epoch)
            .ok_or(Error::NotFound("committed epoch"))?;
        let payouts = if let Some(id) = publisher {
            let addr = self
                .registry()
                .publishers
                .get(id)
                .ok_or(Error::NotFound("publisher"))?
                .payout;
            vec![manifest
                .payouts
                .iter()
                .find(|p| p.publisher == addr)
                .ok_or(Error::NotFound("payout"))?
                .clone()]
        } else {
            manifest.payouts.clone()
        };
        let mut pending = Vec::new();
        let mut hashes = BTreeSet::new();
        for payout in payouts {
            if self.claims.contains_key(&(epoch, payout.publisher)) {
                if publisher.is_some() {
                    return Err(Error::Conflict("payout already claimed"));
                }
                continue;
            }
            if let Some(hash) = self.settlement.query_claim(epoch, payout.publisher).await? {
                hashes.insert(hash.clone());
                self.paid(epoch, payout.publisher, hash)?;
            } else {
                pending.push(payout);
            }
        }
        if !pending.is_empty() {
            let hash = if publisher.is_some() {
                self.settlement.claim_payout(epoch, &pending[0]).await?
            } else {
                self.settlement.claim_batch(epoch, &pending).await?
            };
            for payout in &pending {
                self.paid(epoch, payout.publisher, hash.clone())?;
            }
            hashes.insert(hash);
            let _ = self.refresh_escrow_balance().await;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
            self.last_claim_ms = Some(elapsed_ms);
            if publisher.is_some() {
                self.claim_latencies
                    .insert((epoch, pending[0].publisher), elapsed_ms);
            } else {
                self.last_batch_claim_ms = Some(elapsed_ms);
            }
        }
        Ok(hashes.into_iter().collect())
    }

    fn paid(&mut self, epoch: u64, publisher: Address, tx_hash: String) -> Result<()> {
        if self.claims.contains_key(&(epoch, publisher)) {
            return Ok(());
        }
        self.journal.append(&Event::Paid {
            epoch,
            publisher,
            tx_hash: tx_hash.clone(),
        })?;
        self.claims.insert((epoch, publisher), tx_hash);
        Ok(())
    }

    pub async fn refresh_escrow_balance(&mut self) -> Result<u64> {
        self.invalidate_state_refresh();
        let snapshot = self.escrow_reader().read().await;
        self.apply_escrow_snapshot(snapshot)
    }

    fn invalidate_state_refresh(&mut self) {
        self.escrow_revision = self.escrow_revision.wrapping_add(1);
        self.state_refreshed_at = None;
        self.forced_exit_timing = None;
    }

    fn escrow_reader(&self) -> EscrowReader {
        EscrowReader {
            revision: self.escrow_revision,
            settlement: self.settlement.clone(),
            payers: self
                .registry()
                .agents
                .values()
                .map(|a| a.payer_address)
                .collect(),
            pending_claims: Vec::new(),
        }
    }

    pub(crate) fn stale_state_reader(&self) -> Option<EscrowReader> {
        if self
            .state_refreshed_at
            .is_some_and(|at| at.elapsed() < STATE_REFRESH_TTL)
        {
            return None;
        }
        let mut reader = self.escrow_reader();
        reader.pending_claims = self
            .history
            .values()
            .flat_map(|(manifest, _)| {
                manifest
                    .payouts
                    .iter()
                    .map(|p| (manifest.epoch, p.publisher))
            })
            .filter(|key| !self.claims.contains_key(key))
            .collect();
        Some(reader)
    }

    pub(crate) fn refresh_state(
        &mut self,
        mut snapshot: EscrowSnapshot,
        timing: Option<(u64, u64)>,
    ) {
        for (epoch, publisher, hash) in std::mem::take(&mut snapshot.claims) {
            if let Err(error) = self.paid(epoch, publisher, hash) {
                eprintln!("Could not persist observed claim for epoch {epoch}: {error}");
            }
        }
        if snapshot.revision == self.escrow_revision {
            let _ = self.apply_escrow_snapshot(snapshot);
            self.state_refreshed_at = Some(Instant::now());
            self.forced_exit_timing = timing.filter(|_| !self.escrow_halted);
        }
    }

    fn apply_escrow_snapshot(&mut self, snapshot: EscrowSnapshot) -> Result<u64> {
        self.escrow_halted |= snapshot.halted;
        match snapshot.balances {
            Ok((balance, payers)) => {
                self.cached_unallocated_escrow = Some(balance);
                self.payer_escrow = payers;
                Ok(balance)
            }
            Err(error) => {
                self.cached_unallocated_escrow = None;
                self.payer_escrow.clear();
                Err(error)
            }
        }
    }

    async fn read_payer_escrow(&self, mock_balance: u64) -> Result<BTreeMap<Address, PayerEscrow>> {
        self.escrow_reader().read_payers(mock_balance).await
    }

    fn approval_latency_state(&self) -> Value {
        let mut samples: Vec<_> = self.approval_samples.iter().copied().collect();
        samples.sort_unstable_by(f64::total_cmp);
        let n = samples.len();
        let percentile = |p: usize| (n > 0).then(|| samples[(n * p).div_ceil(100) - 1]);
        json!({
            "samples":n,
            "avg_ms":(n > 0).then(|| samples.iter().sum::<f64>() / n as f64),
            "p50_ms":percentile(50),
            "p95_ms":percentile(95),
        })
    }

    pub(crate) fn crawl_approval_ms(&self, commitment_id: &str) -> Option<f64> {
        self.recent_crawls
            .iter()
            .find(|r| r["paymentResponse"]["commitmentId"].as_str() == Some(commitment_id))
            .and_then(|r| r["approval_ms"].as_f64())
    }

    pub fn state(&self) -> Value {
        let network = self.settlement.network_info();
        let agents: Vec<_> = self.registry().agents.iter().map(|(id, a)| json!({
            "id":id, "name":a.name, "budgetTinybars":a.budget_tinybars.to_string(),
            "payerAddress":display_hex(&a.payer_address), "payerEscrow":self.payer_escrow.get(&a.payer_address),
            "publicCrawlCapacityTinybars":self.public_crawl_capacity(id).unwrap_or_default().to_string(),
            "remainingTinybars":(a.budget_tinybars - self.spent.get(id).copied().unwrap_or_default()).to_string(),
        })).collect();
        let publishers: Vec<_> = self.registry().publishers.iter().map(|(id, p)| {
            let accrued: u128 = self.matrix.iter().filter(|((_, publisher), _)| publisher == id).map(|(_, (_, amount))| u128::from(*amount)).sum();
            json!({"id":id,"name":p.name,"domain":p.domain,"priceTinybars":p.price_tinybars.to_string(),
                "payout":display_hex(&p.payout),"accruedTinybars":accrued.to_string()})
        }).collect();
        let history: Vec<_> = self.history.values().map(|(m, hash)| {
            let payouts: Vec<_> = m.payouts.iter().map(|p| {
                let claim = self.claims.get(&(m.epoch,p.publisher));
                let publisher_ids: Vec<_> = self.registry().publishers.iter()
                    .filter(|(_, publisher)| publisher.payout == p.publisher).map(|(id, _)| id).collect();
                json!({"publisher":display_hex(&p.publisher),"publisherIds":publisher_ids,"amountTinybars":p.amount_tinybars.to_string(),
                    "proof":p.proof.iter().map(|hash| display_hex(hash)).collect::<Vec<_>>(),
                    "status":if claim.is_some() {"PAID"} else {"UNCLAIMED"},"txHash":claim,
                    "hashScan":claim.and_then(|hash| network.tx_link(hash)),
                    "claim_ms":self.claim_latencies.get(&(m.epoch,p.publisher))})
            }).collect();
            json!({"epoch":m.epoch,"claimRoot":display_hex(&m.claim_root),"matrixRoot":display_hex(&m.matrix_root),
                "totalPayout":m.total_payout.to_string(),"txHash":hash,"hashScan":network.tx_link(hash),
                "audit":self.audit_records.get(&m.epoch).map(AuditRecord::state),
                "da_hash":self.da_hashes.get(&m.epoch).map(|hash| display_hex(hash)),
                "committee":self.committee_records.get(&m.epoch),"payouts":payouts,
                "close_ms":self.close_latencies.get(&m.epoch)})
        }).collect();
        let cells: Vec<_> = self.matrix.iter().map(|((agent, publisher), (count, amount))|
            json!({"agentId":agent,"publisherId":publisher,"count":count,"amountTinybars":amount.to_string()})).collect();
        let lanes = self
            .engine
            .as_ref()
            .map(|engine| engine.stats())
            .unwrap_or_default();
        let mut state = json!({"epoch":self.epoch,"engine_mode":"sharded-lanes-wal","engine_lanes":lanes.len(),
        "engine_lane_stats":lanes.iter().enumerate().map(|(lane, sequence)| json!({"lane":lane,"admitted":sequence,"wal_sequence":sequence})).collect::<Vec<_>>(),
        "lane_stats":lanes.iter().enumerate().map(|(lane, sequence)| json!({"lane":lane,"admitted_count":sequence,"wal_seq":sequence})).collect::<Vec<_>>(),
        "approval_latency":self.approval_latency_state(),
        "settlement_metrics":{
            "last_close_ms":self.close_latencies.last_key_value().map(|(_, ms)| ms),
            "avg_close_ms":(!self.close_latencies.is_empty()).then(|| self.close_latencies.values().sum::<f64>() / self.close_latencies.len() as f64),
            "last_claim_ms":self.last_claim_ms,
            "last_batch_claim_ms":self.last_batch_claim_ms,
            "total_paid_crawls":self.accepted.len(),
            "total_committed_epochs":self.history.len(),
            "total_claims":self.claims.len(),
            "compression_ratio":(!self.history.is_empty()).then(|| self.settled_crawls as f64 / self.history.len() as f64),
        },
        "phase":match self.phase {
            Phase::Open=>"OPEN",Phase::Frozen=>"FROZEN",Phase::Validated=>"VALIDATED",Phase::Submitted=>"SUBMITTED",Phase::Committed=>"ROOT_COMMITTED",
        },"stats":{"accepted":self.accepted.len(),"activePairs":self.matrix.len(),"closedEpochs":self.history.len(),
            "settledCrawls":self.settled_crawls,
            "epochCrawls":self.matrix.values().map(|(count, _)| count).sum::<u64>(),
            "epochAccruedTinybars":self.open_epoch_accrued.to_string()},
        "avg_approval_ms":(self.measured_approvals > 0).then(|| self.approval_latency.as_secs_f64() * 1_000.0 / self.measured_approvals as f64),
        "recent_crawls":self.recent_crawls,"escrow_address":display_hex(&network.escrow),"chain_id":network.chain_id,
        "hashscan_base_url":(network.chain_id == 296).then_some("https://hashscan.io/testnet"),
        "token_address":network.token.map(|token| display_hex(&token)),
        "settlement_mode":if self.settlement.is_mock() {"mock"} else {"evm"},"hcs_topic_id":self.audit.topic_id(),
        "asset":network.asset,"escrow_balance_tinybars":self.cached_unallocated_escrow.map(|amount| amount.to_string()),
        "escrow_halted":self.escrow_halted,
        "verifier_mode":if self.committee.is_some() || self.remote_committee.is_some() {"committee-2-of-3"} else {"operator"},
        "committee_mode":if self.remote_committee.is_some() {"remote"} else {"local"},
        "committee_validators":self.remote_committee.as_deref().map(RemoteCommittee::addresses)
            .or_else(|| self.committee.as_ref().map(ValidatorCommittee::addresses)).into_iter().flatten().collect::<Vec<_>>(),
        "matrix":cells,"agents":agents,"publishers":publishers,"history":history,"network":network,
        "benchmark":{"url":"https://github.com/RuoHan-Chen/payments/blob/main/docs/operator-report.md","scope":"local benchmark, not HTTP or Hedera throughput"}});
        if let Some((chain_now, delay)) = self.forced_exit_timing {
            state["forced_exit_chain_now"] = json!(chain_now);
            state["forced_exit_delay"] = json!(delay);
            state["forced_exit_cutoff"] = json!(chain_now.checked_sub(delay));
        }
        state
    }
}

pub(crate) struct EscrowReader {
    revision: u64,
    settlement: Arc<dyn SettlementAdapter>,
    payers: BTreeSet<Address>,
    pending_claims: Vec<(u64, Address)>,
}

pub(crate) struct EscrowSnapshot {
    revision: u64,
    halted: bool,
    balances: Result<(u64, BTreeMap<Address, PayerEscrow>)>,
    claims: Vec<(u64, Address, String)>,
}

impl EscrowSnapshot {
    pub(crate) fn needs_forced_exit_timing(&self) -> bool {
        !self.halted
            && self
                .balances
                .as_ref()
                .is_ok_and(|(_, payers)| payers.values().any(|payer| payer.forced_at != 0))
    }
}

impl EscrowReader {
    pub(crate) async fn read(&self) -> EscrowSnapshot {
        let mut halted = false;
        let balances = async {
            halted = self.settlement.escrow_halted().await?;
            let balance = self.settlement.escrow_balance().await?;
            Ok((balance, self.read_payers(balance).await?))
        }
        .await;
        let mut claims = Vec::new();
        let mut pending = self.pending_claims.iter().copied();
        let mut requests = tokio::task::JoinSet::new();
        loop {
            while requests.len() < 8 {
                let Some((epoch, publisher)) = pending.next() else {
                    break;
                };
                let settlement = self.settlement.clone();
                requests.spawn(async move {
                    settlement
                        .query_claim(epoch, publisher)
                        .await
                        .ok()
                        .flatten()
                        .map(|hash| (epoch, publisher, hash))
                });
            }
            match requests.join_next().await {
                Some(Ok(Some(claim))) => claims.push(claim),
                Some(_) => {}
                None => break,
            }
        }
        EscrowSnapshot {
            revision: self.revision,
            halted,
            balances,
            claims,
        }
    }

    async fn read_payers(&self, mock_balance: u64) -> Result<BTreeMap<Address, PayerEscrow>> {
        let mut payers = BTreeMap::new();
        for &payer in &self.payers {
            let funding = self.settlement.payer_escrow(payer).await?;
            payers.insert(
                payer,
                funding.unwrap_or(PayerEscrow {
                    balance: mock_balance,
                    ..PayerEscrow::default()
                }),
            );
        }
        Ok(payers)
    }
}

fn lane_error(error: LiveError) -> Error {
    match error {
        LiveError::Binding => {
            Error::Invalid("signed epoch, payer, publisher or amount does not match the quote")
        }
        LiveError::Signature => Error::Invalid("invalid sender signature"),
        LiveError::Stale => Error::Conflict("signed request is stale or already accepted"),
        LiveError::Frozen => Error::Conflict("epoch admissions are frozen"),
        LiveError::Receipt => Error::Conflict("could not issue receipt"),
        LiveError::Unavailable => {
            std::io::Error::other("live engine unavailable; restart and recover").into()
        }
        LiveError::Storage(error) => Error::Io(error),
    }
}

fn with_receipt(
    mut record: Accepted,
    epoch: u64,
    approved: &Approved,
    receipt: &PaymentReceipt,
) -> Result<Accepted> {
    record.receipt_b64 = x402::base64(receipt.encode());
    let commitment_id = display_hex(&digest(&serde_json::to_vec(&(
        &record.key,
        epoch,
        &record.receipt_b64,
    ))?));
    record.payment_response = x402::encode(&PaymentResponse {
        success: true,
        commitment_id,
        transaction: String::new(),
        network: x402::NETWORK.into(),
        extra: ReceiptDetails {
            binding: x402::BINDING.into(),
            epoch,
            receipt_b64: record.receipt_b64.clone(),
            acknowledgement_b64: x402::base64(approved.acknowledgement.encode()),
            cumulative_amount: receipt.amount.to_string(),
        },
    })?;
    Ok(record)
}

fn checked_total(values: impl IntoIterator<Item = u64>) -> Result<u128> {
    values.into_iter().try_fold(0u128, |sum, value| {
        sum.checked_add(value.into())
            .ok_or(Error::Conflict("close total overflow"))
    })
}

fn matches_published(manifest: &Manifest, close: &PublishedClose) -> Result<()> {
    if close.claim_root != manifest.claim_root
        || close.matrix_root != manifest.matrix_root
        || close.total_payout != manifest.total_payout
    {
        return Err(Error::Conflict(
            "on-chain close conflicts with frozen manifest",
        ));
    }
    Ok(())
}

fn digest(bytes: &[u8]) -> Hash {
    Hash256::digest(bytes).into()
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time")
        .as_secs()
}
