//! Sender-owned approval lanes with asynchronous settlement and validation.

#![forbid(unsafe_code)]

pub mod bajillion;
pub mod live;

use payments_core::{
    ledger::{Decision, Reason},
    scenario::{Scenario, SpendRule},
    spend::BalanceBook,
    strategy::{AdmissionState, PreparedLaneAdmission},
    trace::Payment,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
    marker::PhantomData,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Instant,
};

pub use bajillion::{BajillionAuthorizer, BajillionClose, BajillionSettler, BajillionValidator};

pub struct EngineConfig {
    pub lanes: usize,
    pub queue_capacity: usize,
    pub scenario: Scenario,
    pub on_thread_start: Option<Arc<dyn Fn(ThreadRole) + Send + Sync>>,
    pub validator: ValidatorMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidatorMode {
    Deferred,
    Concurrent { threads: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadRole {
    Lane(usize),
    Settlement,
    Validator(usize),
}

pub trait OutcomeSink: Send + 'static {
    fn record(&mut self, payment_id: u64, decision: Decision);
}

pub trait Authorizer: Send + Sync + 'static {
    type Request: Send + 'static;
    type SenderState: Default + Send + 'static;
    type Handoff: Send + 'static;

    #[allow(clippy::type_complexity)]
    fn authorize(
        &self,
        request: &Self::Request,
        payment: &Payment,
        epoch: u64,
        sender: &mut Self::SenderState,
        admit: &mut dyn FnMut(&mut dyn FnMut() -> Result<(), Reason>) -> Decision,
    ) -> Decision;

    fn verification_count(&self, _request: &Self::Request, callback_calls: u64) -> u64 {
        callback_calls
    }

    fn handoff(&self, account: u32, sender: &Self::SenderState) -> Option<Self::Handoff>;

    fn handoff_credit_total(&self, handoff: &Self::Handoff) -> u128;

    fn roll_epoch(&self, sender: &mut Self::SenderState);
}

pub trait Settler<H>: Send + 'static {
    type Close: Clone + Send + Sync + 'static;

    fn settle(&mut self, epoch: u64, handoffs: Vec<(u32, H)>) -> Self::Close;
}

pub trait CloseValidator<C>: Send + Sync + 'static {
    fn validate(&self, close: &C) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineReport {
    pub balances: Vec<u64>,
    /// Payment submissions processed by each lane, including rejected submissions.
    pub lane_payments: Vec<u64>,
    /// Nanoseconds spent processing submissions per lane, excluding queue and credit waits.
    pub lane_busy_ns: Vec<u64>,
    /// Nanoseconds spent waiting for deferred credits per lane.
    pub lane_backpressure_wait_ns: Vec<u64>,
    /// Nanoseconds since engine start when each lane hands off each epoch, including terminal.
    pub epoch_handoff_ns: Vec<Vec<u64>>,
    /// Nanoseconds since engine start when settlement delivers credits for each epoch.
    pub epoch_credits_ns: Vec<u64>,
    pub verified: u64,
    pub acknowledged: u64,
    pub faults: u64,
    pub closes: u64,
    pub closes_valid: u64,
    pub closes_invalid: u64,
    pub backpressure_events: u64,
    pub max_validator_backlog: u64,
    pub valid: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EngineError {
    NoLanes,
    SinkCount { lanes: usize, sinks: usize },
    InvalidScenario(String),
    OversuppliedScenario,
    ImmediateWithMultipleLanes,
    NoValidatorThreads,
    InvalidEpoch { expected: u64, actual: u64 },
    EpochOverflow,
    LaneUnavailable(usize),
    SettlementUnavailable,
    InvalidSettlement,
    SettlementClosed,
    LaneMessageClosed(usize),
    LanePanicked(usize),
    SettlementPanicked,
    ValidatorPanicked(usize),
    BalanceInvariant,
}

impl fmt::Display for EngineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLanes => formatter.write_str("engine requires at least one lane"),
            Self::SinkCount { lanes, sinks } => {
                write!(
                    formatter,
                    "engine has {lanes} lanes but {sinks} outcome sinks"
                )
            }
            Self::InvalidScenario(error) => write!(formatter, "invalid scenario: {error}"),
            Self::OversuppliedScenario => {
                formatter.write_str("initial account balances exceed the engine's u64 supply bound")
            }
            Self::ImmediateWithMultipleLanes => {
                formatter.write_str("immediate spending is supported only with one lane")
            }
            Self::NoValidatorThreads => {
                formatter.write_str("concurrent validator mode requires at least one thread")
            }
            Self::InvalidEpoch { expected, actual } => {
                write!(formatter, "expected epoch marker {expected}, got {actual}")
            }
            Self::EpochOverflow => formatter.write_str("engine epoch overflowed u64"),
            Self::LaneUnavailable(lane) => write!(formatter, "lane {lane} is unavailable"),
            Self::SettlementUnavailable => formatter.write_str("settlement thread is unavailable"),
            Self::InvalidSettlement => {
                formatter.write_str("settlement thread received an invalid message")
            }
            Self::SettlementClosed => {
                formatter.write_str("settlement thread closed before all lanes stopped")
            }
            Self::LaneMessageClosed(lane) => write!(formatter, "lane {lane} message queue closed"),
            Self::LanePanicked(lane) => write!(formatter, "lane {lane} panicked"),
            Self::SettlementPanicked => formatter.write_str("settlement thread panicked"),
            Self::ValidatorPanicked(validator) => {
                write!(formatter, "validator {validator} panicked")
            }
            Self::BalanceInvariant => formatter.write_str("engine balance invariant failed"),
        }
    }
}

impl std::error::Error for EngineError {}

enum LaneMessage<R> {
    Submit { payment: Payment, request: R },
    EndEpoch(u64),
    Shutdown,
}

#[derive(Clone, Copy)]
struct Credit {
    payer: u32,
    account: usize,
    amount: u64,
}

#[derive(Clone, Copy)]
struct DeliveredCredit {
    account: usize,
    amount: u64,
    total_already_counted: bool,
}

struct CreditDelivery {
    epoch: u64,
    credits: Vec<DeliveredCredit>,
}

struct SettlementReport<H> {
    handoffs: Vec<(u32, H)>,
    accepted_by_payer: HashMap<u32, u128>,
    credits: Vec<Credit>,
}

enum SettlementMessage<H> {
    Report {
        lane: usize,
        epoch: u64,
        report: SettlementReport<H>,
        terminal: bool,
    },
}

struct LaneSummary {
    balances: Vec<u64>,
    lane_payments: u64,
    lane_busy_ns: u64,
    lane_backpressure_wait_ns: u64,
    epoch_handoff_ns: Vec<u64>,
    debits: HashMap<usize, u128>,
    verified: u64,
    acknowledged: u64,
    faults: u64,
    backpressure_events: u64,
}

struct LaneContext<A: Authorizer> {
    lane: usize,
    lanes: usize,
    engine_started: Instant,
    scenario: Scenario,
    authorizer: Arc<A>,
    settlement_sender: mpsc::Sender<SettlementMessage<A::Handoff>>,
    credits_receiver: Option<Receiver<CreditDelivery>>,
}

struct EpochSettlement<H> {
    reports: Vec<Option<SettlementReport<H>>>,
}

impl<H> EpochSettlement<H> {
    fn new(lanes: usize) -> Self {
        Self {
            reports: (0..lanes).map(|_| None).collect(),
        }
    }
}

struct SettlementSummary {
    incoming: Vec<u128>,
    epoch_credits_ns: Vec<u64>,
}

struct SettlementContext<A, S>
where
    A: Authorizer,
    S: Settler<A::Handoff>,
{
    receiver: Receiver<SettlementMessage<A::Handoff>>,
    delivery_senders: Vec<mpsc::Sender<CreditDelivery>>,
    engine_started: Instant,
    lanes: usize,
    accounts: usize,
    spend_rule: SpendRule,
    authorizer: Arc<A>,
    settler: S,
    validator_sender: Option<mpsc::Sender<ValidatorMessage<S::Close>>>,
    validator_mode: ValidatorMode,
    close_store: Arc<Mutex<BTreeMap<u64, S::Close>>>,
    metrics: Arc<EngineMetrics>,
}

#[derive(Default)]
struct EngineMetrics {
    closes: AtomicU64,
    closes_valid: AtomicU64,
    closes_invalid: AtomicU64,
    pending_validator: AtomicU64,
    max_validator_backlog: AtomicU64,
    credits_valid: AtomicBool,
}

impl EngineMetrics {
    fn new() -> Self {
        Self {
            credits_valid: AtomicBool::new(true),
            ..Self::default()
        }
    }

    fn record_validation(&self, valid: bool) {
        if valid {
            self.closes_valid.fetch_add(1, Ordering::Relaxed);
        } else {
            self.closes_invalid.fetch_add(1, Ordering::Relaxed);
        }
        self.pending_validator.fetch_sub(1, Ordering::Relaxed);
    }

    fn queue_validation(&self) {
        let pending = self.pending_validator.fetch_add(1, Ordering::Relaxed) + 1;
        self.max_validator_backlog
            .fetch_max(pending, Ordering::Relaxed);
    }
}

enum ValidatorMessage<C> {
    Validate(C),
}

pub struct Engine<A: Authorizer, S: Settler<A::Handoff>, V> {
    senders: Vec<SyncSender<LaneMessage<A::Request>>>,
    joins: Vec<JoinHandle<Result<LaneSummary, EngineError>>>,
    settlement_join: Option<JoinHandle<Result<SettlementSummary, EngineError>>>,
    validator_joins: Vec<JoinHandle<()>>,
    validator: Arc<V>,
    validator_mode: ValidatorMode,
    close_store: Arc<Mutex<BTreeMap<u64, S::Close>>>,
    taken_closes: Arc<Mutex<BTreeSet<u64>>>,
    metrics: Arc<EngineMetrics>,
    scenario: Scenario,
    lanes: usize,
    next_epoch: Mutex<u64>,
    _types: PhantomData<fn() -> (A, S)>,
}

impl<A, S, V> Engine<A, S, V>
where
    A: Authorizer,
    S: Settler<A::Handoff>,
    V: CloseValidator<S::Close>,
{
    pub fn new(
        config: EngineConfig,
        authorizer: A,
        sinks: Vec<Box<dyn OutcomeSink>>,
        settler: S,
        validator: V,
    ) -> Result<Self, EngineError> {
        if config.lanes == 0 {
            return Err(EngineError::NoLanes);
        }
        if sinks.len() != config.lanes {
            return Err(EngineError::SinkCount {
                lanes: config.lanes,
                sinks: sinks.len(),
            });
        }
        config
            .scenario
            .validate()
            .map_err(|error| EngineError::InvalidScenario(error.to_string()))?;
        let total_supply =
            u128::from(config.scenario.accounts) * u128::from(config.scenario.initial_balance);
        if total_supply > u128::from(u64::MAX) {
            return Err(EngineError::OversuppliedScenario);
        }
        if config.scenario.spend_rule == SpendRule::Immediate && config.lanes > 1 {
            return Err(EngineError::ImmediateWithMultipleLanes);
        }
        if matches!(config.validator, ValidatorMode::Concurrent { threads: 0 }) {
            return Err(EngineError::NoValidatorThreads);
        }

        let engine_started = Instant::now();
        let authorizer = Arc::new(authorizer);
        let validator = Arc::new(validator);
        let metrics = Arc::new(EngineMetrics::new());
        let close_store = Arc::new(Mutex::new(BTreeMap::new()));
        let taken_closes = Arc::new(Mutex::new(BTreeSet::new()));
        let (validator_sender, validator_joins) = match config.validator {
            ValidatorMode::Deferred => (None, Vec::new()),
            ValidatorMode::Concurrent { threads } => {
                let (sender, receiver) = mpsc::channel::<ValidatorMessage<S::Close>>();
                let receiver = Arc::new(Mutex::new(receiver));
                let mut joins = Vec::with_capacity(threads);
                for index in 0..threads {
                    let receiver = Arc::clone(&receiver);
                    let validator = Arc::clone(&validator);
                    let metrics = Arc::clone(&metrics);
                    let on_thread_start = config.on_thread_start.clone();
                    joins.push(thread::spawn(move || {
                        if let Some(on_thread_start) = on_thread_start {
                            on_thread_start(ThreadRole::Validator(index));
                        }
                        loop {
                            let message = match receiver.lock() {
                                Ok(receiver) => receiver.recv(),
                                Err(_) => break,
                            };
                            match message {
                                Ok(ValidatorMessage::Validate(close)) => {
                                    metrics.record_validation(validator.validate(&close));
                                }
                                Err(_) => break,
                            }
                        }
                    }));
                }
                (Some(sender), joins)
            }
        };

        let deferred = config.scenario.spend_rule == SpendRule::DeferredTwoEpochs;
        let mut delivery_senders = Vec::new();
        let mut credit_receivers = Vec::new();
        if deferred {
            for _ in 0..config.lanes {
                let (delivery_sender, delivery_receiver) = mpsc::channel();
                delivery_senders.push(delivery_sender);
                credit_receivers.push(delivery_receiver);
            }
        }

        let (settlement_sender, settlement_receiver) = mpsc::channel();
        let settlement_authorizer = Arc::clone(&authorizer);
        let settlement_store = Arc::clone(&close_store);
        let settlement_metrics = Arc::clone(&metrics);
        let settlement_scenario = config.scenario.clone();
        let settlement_validator = validator_sender;
        let settlement_mode = config.validator;
        let settlement_on_thread_start = config.on_thread_start.clone();
        let settlement_lanes = config.lanes;
        let settlement_engine_started = engine_started;
        let settlement_join = Some(thread::spawn(move || {
            if let Some(on_thread_start) = settlement_on_thread_start {
                on_thread_start(ThreadRole::Settlement);
            }
            settlement_loop(SettlementContext {
                receiver: settlement_receiver,
                delivery_senders,
                engine_started: settlement_engine_started,
                lanes: settlement_lanes,
                accounts: settlement_scenario.accounts as usize,
                spend_rule: settlement_scenario.spend_rule,
                authorizer: settlement_authorizer,
                settler,
                validator_sender: settlement_validator,
                validator_mode: settlement_mode,
                close_store: settlement_store,
                metrics: settlement_metrics,
            })
        }));

        let mut senders = Vec::with_capacity(config.lanes);
        let mut joins = Vec::with_capacity(config.lanes);
        for (lane, sink) in sinks.into_iter().enumerate() {
            let (sender, receiver) = mpsc::sync_channel(config.queue_capacity);
            senders.push(sender);
            let scenario = config.scenario.clone();
            let authorizer = Arc::clone(&authorizer);
            let settlement_sender = settlement_sender.clone();
            let lane_engine_started = engine_started;
            let credits_receiver = if deferred {
                Some(credit_receivers.remove(0))
            } else {
                None
            };
            let context = LaneContext {
                lane,
                lanes: config.lanes,
                engine_started: lane_engine_started,
                scenario,
                authorizer,
                settlement_sender,
                credits_receiver,
            };
            let on_thread_start = config.on_thread_start.clone();
            joins.push(thread::spawn(move || {
                if let Some(on_thread_start) = on_thread_start {
                    on_thread_start(ThreadRole::Lane(lane));
                }
                lane_loop(context, receiver, sink)
            }));
        }
        drop(settlement_sender);

        Ok(Self {
            senders,
            joins,
            settlement_join,
            validator_joins,
            validator,
            validator_mode: config.validator,
            close_store,
            taken_closes,
            metrics,
            scenario: config.scenario,
            lanes: config.lanes,
            next_epoch: Mutex::new(0),
            _types: PhantomData,
        })
    }

    pub fn submit(&self, payment: Payment, request: A::Request) -> Result<(), EngineError> {
        let lane = if payment.payer < self.scenario.accounts {
            payment.payer as usize % self.lanes
        } else {
            0
        };
        self.senders[lane]
            .send(LaneMessage::Submit { payment, request })
            .map_err(|_| EngineError::LaneUnavailable(lane))
    }

    pub fn take_close(&self, epoch: u64) -> Option<S::Close> {
        let close = self.close_store.lock().ok()?.get(&epoch)?.clone();
        if !self.taken_closes.lock().ok()?.insert(epoch) {
            return None;
        }
        Some(close)
    }

    pub fn end_epoch(&self, epoch: u64) -> Result<(), EngineError> {
        let mut next_epoch = self
            .next_epoch
            .lock()
            .map_err(|_| EngineError::EpochOverflow)?;
        if *next_epoch != epoch {
            return Err(EngineError::InvalidEpoch {
                expected: *next_epoch,
                actual: epoch,
            });
        }
        let next = epoch.checked_add(1).ok_or(EngineError::EpochOverflow)?;
        for (lane, sender) in self.senders.iter().enumerate() {
            sender
                .send(LaneMessage::EndEpoch(epoch))
                .map_err(|_| EngineError::LaneUnavailable(lane))?;
        }
        *next_epoch = next;
        Ok(())
    }

    pub fn shutdown(self) -> Result<EngineReport, EngineError> {
        self.shutdown_with_closes().map(|(report, _)| report)
    }

    pub fn shutdown_with_closes(
        self,
    ) -> Result<(EngineReport, BTreeMap<u64, S::Close>), EngineError> {
        let Self {
            senders,
            joins,
            settlement_join,
            validator_joins,
            validator,
            validator_mode,
            close_store,
            taken_closes,
            metrics,
            scenario,
            ..
        } = self;
        let mut failure = None;
        for (lane, sender) in senders.iter().enumerate() {
            if sender.send(LaneMessage::Shutdown).is_err() && failure.is_none() {
                failure = Some(EngineError::LaneUnavailable(lane));
            }
        }
        drop(senders);

        let mut lane_summaries = Vec::with_capacity(joins.len());
        for (lane, join) in joins.into_iter().enumerate() {
            match join.join() {
                Ok(Ok(summary)) => lane_summaries.push(summary),
                Ok(Err(error)) if failure.is_none() => failure = Some(error),
                Err(_) if failure.is_none() => failure = Some(EngineError::LanePanicked(lane)),
                _ => {}
            }
        }

        let settlement = match settlement_join {
            Some(join) => match join.join() {
                Ok(Ok(summary)) => Some(summary),
                Ok(Err(error)) => {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                    None
                }
                Err(_) => {
                    if failure.is_none() {
                        failure = Some(EngineError::SettlementPanicked);
                    }
                    None
                }
            },
            None => None,
        };

        if validator_mode == ValidatorMode::Deferred {
            if let Ok(closes) = close_store.lock() {
                let closes = closes.values().cloned().collect::<Vec<_>>();
                metrics
                    .pending_validator
                    .store(closes.len() as u64, Ordering::Relaxed);
                metrics
                    .max_validator_backlog
                    .fetch_max(closes.len() as u64, Ordering::Relaxed);
                for close in closes {
                    metrics.record_validation(validator.validate(&close));
                }
            } else if failure.is_none() {
                failure = Some(EngineError::InvalidSettlement);
            }
        }
        for (index, join) in validator_joins.into_iter().enumerate() {
            if join.join().is_err() && failure.is_none() {
                failure = Some(EngineError::ValidatorPanicked(index));
            }
        }

        if let Some(error) = failure {
            return Err(error);
        }
        let settlement = settlement.ok_or(EngineError::SettlementUnavailable)?;

        let verified = lane_summaries.iter().map(|summary| summary.verified).sum();
        let acknowledged = lane_summaries
            .iter()
            .map(|summary| summary.acknowledged)
            .sum();
        let faults = lane_summaries.iter().map(|summary| summary.faults).sum();
        let backpressure_events = lane_summaries
            .iter()
            .map(|summary| summary.backpressure_events)
            .sum();
        let lane_payments = lane_summaries
            .iter()
            .map(|summary| summary.lane_payments)
            .collect();
        let lane_busy_ns = lane_summaries
            .iter()
            .map(|summary| summary.lane_busy_ns)
            .collect();
        let lane_backpressure_wait_ns = lane_summaries
            .iter()
            .map(|summary| summary.lane_backpressure_wait_ns)
            .collect();
        let epoch_handoff_ns = lane_summaries
            .iter_mut()
            .map(|summary| std::mem::take(&mut summary.epoch_handoff_ns))
            .collect();
        let SettlementSummary {
            incoming,
            epoch_credits_ns,
        } = settlement;
        let balances = if scenario.spend_rule == SpendRule::Immediate {
            lane_summaries
                .into_iter()
                .next()
                .ok_or(EngineError::BalanceInvariant)?
                .balances
        } else {
            let mut debits = vec![0_u128; scenario.accounts as usize];
            for summary in lane_summaries {
                for (account, amount) in summary.debits {
                    debits[account] = debits[account]
                        .checked_add(amount)
                        .ok_or(EngineError::BalanceInvariant)?;
                }
            }
            incoming
                .into_iter()
                .zip(debits)
                .map(|(incoming, debited)| {
                    let total = u128::from(scenario.initial_balance)
                        .checked_add(incoming)
                        .and_then(|total| total.checked_sub(debited))
                        .ok_or(EngineError::BalanceInvariant)?;
                    u64::try_from(total).map_err(|_| EngineError::BalanceInvariant)
                })
                .collect::<Result<Vec<_>, _>>()?
        };

        let taken_closes = taken_closes
            .lock()
            .map_err(|_| EngineError::InvalidSettlement)?
            .clone();
        let closes = close_store
            .lock()
            .map_err(|_| EngineError::InvalidSettlement)?
            .iter()
            .filter(|(epoch, _)| !taken_closes.contains(*epoch))
            .map(|(&epoch, close)| (epoch, close.clone()))
            .collect();

        Ok((
            EngineReport {
                balances,
                lane_payments,
                lane_busy_ns,
                lane_backpressure_wait_ns,
                epoch_handoff_ns,
                epoch_credits_ns,
                verified,
                acknowledged,
                faults,
                closes: metrics.closes.load(Ordering::Relaxed),
                closes_valid: metrics.closes_valid.load(Ordering::Relaxed),
                closes_invalid: metrics.closes_invalid.load(Ordering::Relaxed),
                backpressure_events,
                max_validator_backlog: metrics.max_validator_backlog.load(Ordering::Relaxed),
                valid: faults == 0
                    && metrics.closes_invalid.load(Ordering::Relaxed) == 0
                    && metrics.credits_valid.load(Ordering::Relaxed),
            },
            closes,
        ))
    }
}

fn lane_loop<A: Authorizer>(
    context: LaneContext<A>,
    receiver: Receiver<LaneMessage<A::Request>>,
    mut sink: Box<dyn OutcomeSink>,
) -> Result<LaneSummary, EngineError> {
    let LaneContext {
        lane,
        lanes,
        engine_started,
        scenario,
        authorizer,
        settlement_sender,
        credits_receiver,
    } = context;
    let mut admission = AdmissionState::new(scenario.accounts);
    let mut balances = BalanceBook::new(
        scenario.accounts,
        scenario.initial_balance,
        scenario.spend_rule,
    );
    let mut sender_states = HashMap::<u32, A::SenderState>::new();
    let mut invalid_sender = A::SenderState::default();
    let mut epoch = 0_u64;
    let mut outbox = Vec::new();
    let mut accepted_by_payer = HashMap::<u32, u128>::new();
    let mut debits = HashMap::<usize, u128>::new();
    let mut verified = 0_u64;
    let mut acknowledged = 0_u64;
    let mut faults = 0_u64;
    let mut backpressure_events = 0_u64;
    let mut lane_payments = 0_u64;
    let mut lane_busy_ns = 0_u64;
    let mut lane_backpressure_wait_ns = 0_u64;
    let mut epoch_handoff_ns = Vec::new();

    loop {
        let message = receiver
            .recv()
            .map_err(|_| EngineError::LaneMessageClosed(lane))?;
        match message {
            LaneMessage::Submit { payment, request } => {
                lane_payments += 1;
                let busy_started = Instant::now();
                let sender = if payment.payer < scenario.accounts {
                    sender_states.entry(payment.payer).or_default()
                } else {
                    &mut invalid_sender
                };
                let mut prepared_admission: Option<PreparedLaneAdmission> = None;
                let mut checks = 0_u64;
                let decision = {
                    let mut admit = |authorization_check: &mut dyn FnMut()
                        -> Result<(), Reason>| {
                        let mut checked = || {
                            checks += 1;
                            authorization_check()
                        };
                        match admission.prepare_with_balance_book(
                            &payment,
                            &mut checked,
                            &mut balances,
                            (scenario.spend_rule == SpendRule::DeferredTwoEpochs).then_some(epoch),
                            payment.payee as usize % lanes == lane,
                        ) {
                            Ok(prepared) => {
                                prepared_admission = Some(prepared);
                                Decision::Accepted
                            }
                            Err(decision) => decision,
                        }
                    };
                    authorizer.authorize(&request, &payment, epoch, sender, &mut admit)
                };
                verified += authorizer.verification_count(&request, checks);

                if decision == Decision::Accepted {
                    let Some(prepared) = prepared_admission.take() else {
                        faults += 1;
                        sink.record(payment.id, Decision::Rejected(Reason::Malformed));
                        lane_busy_ns =
                            lane_busy_ns.saturating_add(busy_started.elapsed().as_nanos() as u64);
                        continue;
                    };
                    admission.commit_prepared_with_balance_book(prepared, &mut balances);
                    let payer = payment.payer as usize;
                    let debit = debits.entry(payer).or_default();
                    *debit = debit
                        .checked_add(u128::from(payment.amount))
                        .ok_or(EngineError::BalanceInvariant)?;
                    let accepted = accepted_by_payer.entry(payment.payer).or_default();
                    *accepted = accepted
                        .checked_add(u128::from(payment.amount))
                        .ok_or(EngineError::BalanceInvariant)?;
                    outbox.push(Credit {
                        payer: payment.payer,
                        account: payment.payee as usize,
                        amount: payment.amount,
                    });
                } else if prepared_admission.take().is_some() {
                    faults += 1;
                }
                if decision == Decision::Accepted {
                    acknowledged += 1;
                }
                sink.record(payment.id, decision);
                lane_busy_ns =
                    lane_busy_ns.saturating_add(busy_started.elapsed().as_nanos() as u64);
            }
            LaneMessage::EndEpoch(marker) => {
                if marker != epoch {
                    return Err(EngineError::InvalidEpoch {
                        expected: epoch,
                        actual: marker,
                    });
                }
                let handoffs = sender_states
                    .iter()
                    .filter_map(|(account, state)| {
                        authorizer
                            .handoff(*account, state)
                            .map(|handoff| (*account, handoff))
                    })
                    .collect();
                let handoff_ns = engine_started.elapsed().as_nanos() as u64;
                settlement_sender
                    .send(SettlementMessage::Report {
                        lane,
                        epoch,
                        report: SettlementReport {
                            handoffs,
                            accepted_by_payer: std::mem::take(&mut accepted_by_payer),
                            credits: std::mem::take(&mut outbox),
                        },
                        terminal: false,
                    })
                    .map_err(|_| EngineError::SettlementUnavailable)?;
                epoch_handoff_ns.push(handoff_ns);
                for state in sender_states.values_mut() {
                    authorizer.roll_epoch(state);
                }
                if epoch > 0 && scenario.spend_rule == SpendRule::DeferredTwoEpochs {
                    let receiver = credits_receiver
                        .as_ref()
                        .ok_or(EngineError::SettlementUnavailable)?;
                    let delivery = match receiver.try_recv() {
                        Ok(delivery) => delivery,
                        Err(mpsc::TryRecvError::Empty) => {
                            backpressure_events += 1;
                            let wait_started = Instant::now();
                            let delivery = receiver.recv();
                            lane_backpressure_wait_ns = lane_backpressure_wait_ns
                                .saturating_add(wait_started.elapsed().as_nanos() as u64);
                            delivery.map_err(|_| EngineError::SettlementClosed)?
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            return Err(EngineError::SettlementClosed);
                        }
                    };
                    if delivery.epoch != epoch - 1 {
                        return Err(EngineError::InvalidSettlement);
                    }
                    for credit in delivery.credits {
                        if credit.account % lanes != lane
                            || !balances.release_deferred_credit(
                                credit.account,
                                credit.amount,
                                credit.total_already_counted,
                            )
                        {
                            return Err(EngineError::BalanceInvariant);
                        }
                    }
                }
                epoch = epoch.checked_add(1).ok_or(EngineError::EpochOverflow)?;
            }
            LaneMessage::Shutdown => {
                let handoffs = sender_states
                    .iter()
                    .filter_map(|(account, state)| {
                        authorizer
                            .handoff(*account, state)
                            .map(|handoff| (*account, handoff))
                    })
                    .collect();
                let handoff_ns = engine_started.elapsed().as_nanos() as u64;
                settlement_sender
                    .send(SettlementMessage::Report {
                        lane,
                        epoch,
                        report: SettlementReport {
                            handoffs,
                            accepted_by_payer: std::mem::take(&mut accepted_by_payer),
                            credits: std::mem::take(&mut outbox),
                        },
                        terminal: true,
                    })
                    .map_err(|_| EngineError::SettlementUnavailable)?;
                epoch_handoff_ns.push(handoff_ns);
                return Ok(LaneSummary {
                    balances: balances.balances().to_vec(),
                    lane_payments,
                    lane_busy_ns,
                    lane_backpressure_wait_ns,
                    epoch_handoff_ns,
                    debits,
                    verified,
                    acknowledged,
                    faults,
                    backpressure_events,
                });
            }
        }
    }
}

fn settlement_loop<A, S>(context: SettlementContext<A, S>) -> Result<SettlementSummary, EngineError>
where
    A: Authorizer,
    S: Settler<A::Handoff>,
{
    let SettlementContext {
        receiver,
        delivery_senders,
        engine_started,
        lanes,
        accounts,
        spend_rule,
        authorizer,
        mut settler,
        validator_sender,
        validator_mode,
        close_store,
        metrics,
    } = context;
    let mut incoming = vec![0_u128; accounts];
    let mut epochs = BTreeMap::<u64, EpochSettlement<A::Handoff>>::new();
    let mut closed_lanes = vec![false; lanes];
    let mut closed_count = 0;
    let mut terminal_epoch = None;
    let mut terminal_handoffs = Vec::new();
    let mut epoch_credits_ns = Vec::new();

    while closed_count < lanes {
        match receiver.recv().map_err(|_| EngineError::SettlementClosed)? {
            SettlementMessage::Report {
                lane,
                epoch,
                mut report,
                terminal,
            } => {
                if lane >= lanes || (terminal && closed_lanes[lane]) {
                    return Err(EngineError::InvalidSettlement);
                }
                if closed_lanes[lane] {
                    return Err(EngineError::InvalidSettlement);
                }
                if !credit_report_matches(lane, lanes, accounts, authorizer.as_ref(), &report) {
                    metrics.credits_valid.store(false, Ordering::Relaxed);
                }
                for credit in &report.credits {
                    if credit.account >= accounts {
                        metrics.credits_valid.store(false, Ordering::Relaxed);
                        continue;
                    }
                    incoming[credit.account] = incoming[credit.account]
                        .checked_add(u128::from(credit.amount))
                        .ok_or(EngineError::BalanceInvariant)?;
                }
                if terminal {
                    if terminal_epoch.is_some_and(|terminal_epoch| terminal_epoch != epoch) {
                        return Err(EngineError::InvalidSettlement);
                    }
                    terminal_epoch = Some(epoch);
                    terminal_handoffs.append(&mut report.handoffs);
                    closed_lanes[lane] = true;
                    closed_count += 1;
                } else {
                    let state = epochs
                        .entry(epoch)
                        .or_insert_with(|| EpochSettlement::new(lanes));
                    if state.reports[lane].replace(report).is_some() {
                        return Err(EngineError::InvalidSettlement);
                    }
                }
            }
        }

        let ready_epochs = epochs
            .iter()
            .filter_map(|(epoch, state)| {
                state.reports.iter().all(Option::is_some).then_some(*epoch)
            })
            .collect::<Vec<_>>();
        for epoch in ready_epochs {
            let state = epochs
                .remove(&epoch)
                .ok_or(EngineError::InvalidSettlement)?;
            let mut reports = state
                .reports
                .into_iter()
                .map(|report| report.ok_or(EngineError::InvalidSettlement))
                .collect::<Result<Vec<_>, _>>()?;
            let mut handoffs = Vec::new();
            for report in &mut reports {
                handoffs.append(&mut report.handoffs);
            }
            handoffs.sort_by_key(|(account, _)| *account);
            if handoffs.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                metrics.credits_valid.store(false, Ordering::Relaxed);
            }
            settle_and_record_close(
                epoch,
                handoffs,
                &mut settler,
                validator_sender.as_ref(),
                validator_mode,
                close_store.as_ref(),
                metrics.as_ref(),
            )?;

            if spend_rule == SpendRule::DeferredTwoEpochs {
                let mut grouped = (0..lanes)
                    .map(|_| BTreeMap::<(usize, bool), u128>::new())
                    .collect::<Vec<_>>();
                for (source_lane, report) in reports.iter().enumerate() {
                    for credit in &report.credits {
                        if credit.account >= accounts {
                            metrics.credits_valid.store(false, Ordering::Relaxed);
                            continue;
                        }
                        let destination = credit.account % lanes;
                        let total_already_counted = source_lane == destination;
                        let total = grouped[destination]
                            .entry((credit.account, total_already_counted))
                            .or_default();
                        *total = total
                            .checked_add(u128::from(credit.amount))
                            .ok_or(EngineError::BalanceInvariant)?;
                    }
                }
                for (lane, credits) in grouped.into_iter().enumerate() {
                    let mut result = Vec::with_capacity(credits.len());
                    for ((account, total_already_counted), amount) in credits {
                        result.push(DeliveredCredit {
                            account,
                            amount: u64::try_from(amount)
                                .map_err(|_| EngineError::BalanceInvariant)?,
                            total_already_counted,
                        });
                    }
                    let sender = delivery_senders
                        .get(lane)
                        .ok_or(EngineError::SettlementUnavailable)?;
                    let _ = sender.send(CreditDelivery {
                        epoch,
                        credits: result,
                    });
                }
                epoch_credits_ns.push(engine_started.elapsed().as_nanos() as u64);
            }
        }
    }

    if !terminal_handoffs.is_empty() {
        let epoch = terminal_epoch.ok_or(EngineError::InvalidSettlement)?;
        terminal_handoffs.sort_by_key(|(account, _)| *account);
        if terminal_handoffs
            .windows(2)
            .any(|pair| pair[0].0 == pair[1].0)
        {
            metrics.credits_valid.store(false, Ordering::Relaxed);
        }
        settle_and_record_close(
            epoch,
            terminal_handoffs,
            &mut settler,
            validator_sender.as_ref(),
            validator_mode,
            close_store.as_ref(),
            metrics.as_ref(),
        )?;
    }

    Ok(SettlementSummary {
        incoming,
        epoch_credits_ns,
    })
}

fn settle_and_record_close<H, S>(
    epoch: u64,
    handoffs: Vec<(u32, H)>,
    settler: &mut S,
    validator_sender: Option<&mpsc::Sender<ValidatorMessage<S::Close>>>,
    validator_mode: ValidatorMode,
    close_store: &Mutex<BTreeMap<u64, S::Close>>,
    metrics: &EngineMetrics,
) -> Result<(), EngineError>
where
    S: Settler<H>,
{
    let close = settler.settle(epoch, handoffs);
    metrics.closes.fetch_add(1, Ordering::Relaxed);
    close_store
        .lock()
        .map_err(|_| EngineError::InvalidSettlement)?
        .insert(epoch, close.clone());

    if matches!(validator_mode, ValidatorMode::Concurrent { .. }) {
        metrics.queue_validation();
        match validator_sender {
            Some(sender) if sender.send(ValidatorMessage::Validate(close)).is_ok() => {}
            _ => metrics.record_validation(false),
        }
    }
    Ok(())
}

fn credit_report_matches<A: Authorizer>(
    lane: usize,
    lanes: usize,
    accounts: usize,
    authorizer: &A,
    report: &SettlementReport<A::Handoff>,
) -> bool {
    let mut actual = BTreeMap::<u32, u128>::new();
    for credit in &report.credits {
        if credit.payer as usize >= accounts
            || credit.account >= accounts
            || credit.payer as usize % lanes != lane
        {
            return false;
        }
        let total = actual.entry(credit.payer).or_default();
        let Some(next) = total.checked_add(u128::from(credit.amount)) else {
            return false;
        };
        *total = next;
    }
    let accepted = report
        .accepted_by_payer
        .iter()
        .filter(|(_, total)| **total != 0)
        .map(|(account, total)| (*account, *total))
        .collect::<BTreeMap<_, _>>();
    if actual != accepted {
        return false;
    }

    let mut handoff_totals = BTreeMap::new();
    for (account, handoff) in &report.handoffs {
        if *account as usize >= accounts || *account as usize % lanes != lane {
            return false;
        }
        if handoff_totals
            .insert(*account, authorizer.handoff_credit_total(handoff))
            .is_some()
        {
            return false;
        }
    }
    handoff_totals == accepted
}

#[cfg(test)]
mod tests;
