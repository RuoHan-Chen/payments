use crate::config::BenchConfig;
use crate::environment::Environment;
use crate::watchdog::Watchdog;
use payments_commonware::BajillionPartial;
use payments_core::strategy::{self, hash_balances, Strategy};
use payments_core::{Decision, Payment, Run, Scenario, TraceGenerator};
use payments_gateway_model::GatewayModel;
use rand::seq::SliceRandom;
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::Serialize;
use std::time::{Duration, Instant};

/// Canonical size of one payment record; the individual strategy settles one per payment.
const PAYMENT_BYTES: u64 = 96;
/// How often the measured loop looks at the watchdog and the clock.
const SAFETY_CHECK_INTERVAL: usize = 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Termination {
    Completed,
    CorrectnessFailure,
    /// Resident memory or swap growth crossed its limit.
    MemoryLimit,
    TimeLimit,
}

/// One measured strategy run. Completion figures describe a finite trace, not sustainable load.
#[derive(Clone, Debug, Serialize)]
pub struct Record {
    pub bench: String,
    pub scenario: String,
    pub strategy: &'static str,
    pub repetition: u32,
    /// Position of this strategy in the repetition's randomized order.
    pub order_index: usize,
    pub termination: Termination,
    pub valid: bool,
    pub seed: u64,
    pub workload: String,
    pub accounts: u32,
    pub payments: u64,
    pub batch_size: usize,
    /// Payments per signature-verification group; 1 means one check per submit.
    pub verify_batch: usize,
    pub workers: u32,
    pub storage: &'static str,
    pub accepted: u64,
    pub rejected: u64,
    pub total_seconds: f64,
    /// Signature check, admission checks and admission: the normalized acknowledgment.
    pub submit_seconds: f64,
    pub close_seconds: f64,
    pub apply_seconds: f64,
    pub submit_p50_us: f64,
    pub submit_p95_us: f64,
    pub submit_p99_us: f64,
    /// Accepted payments divided by total completion time.
    pub completion_payments_per_second: f64,
    /// Accepted payments divided by close plus apply time. Empty when the strategy has no
    /// separate settlement step.
    pub settlement_payments_per_second: Option<f64>,
    pub cpu_seconds: f64,
    pub cpu_seconds_per_million_accepted: f64,
    pub peak_rss_bytes: u64,
    pub closes: u64,
    pub settlement_entries: u64,
    pub settlement_bytes: u64,
    pub settlement_bytes_per_accepted: f64,
    pub entry_compression: f64,
    pub byte_compression: f64,
    pub signature_verifications: u64,
    pub trace_checksum: String,
    pub final_hash: String,
    #[serde(flatten)]
    pub environment: Environment,
}

#[allow(unsafe_code)]
pub(crate) fn process_cpu_seconds() -> f64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `usage` points to writable storage of the right size, and getrusage fills it.
    let usage = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return 0.0;
        }
        usage.assume_init()
    };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

fn percentile_us(sorted_nanos: &[u64], quantile: f64) -> f64 {
    if sorted_nanos.is_empty() {
        return 0.0;
    }
    let rank = (quantile * sorted_nanos.len() as f64).ceil() as usize;
    sorted_nanos[rank.clamp(1, sorted_nanos.len()) - 1] as f64 / 1e3
}

fn ratio(numerator: f64, denominator: f64) -> f64 {
    if denominator > 0.0 {
        numerator / denominator
    } else {
        0.0
    }
}

struct Measured {
    termination: Termination,
    decisions: Vec<Decision>,
    submit_nanos: Vec<u64>,
    total: Duration,
    close: Duration,
    apply: Duration,
    cpu_seconds: f64,
    closes: u64,
    entries: u64,
    bytes: u64,
}

#[allow(clippy::too_many_arguments)]
fn measure(
    strategy: &mut dyn Strategy,
    trace: &[Payment],
    batch_size: usize,
    verify_batch: usize,
    workers: u32,
    parallel_submit: bool,
    watchdog: &Watchdog,
    max_run: Duration,
) -> Measured {
    strategy.reset();
    let mut decisions = Vec::with_capacity(trace.len());
    let mut submit_nanos = Vec::with_capacity(trace.len());
    let mut measured = Measured {
        termination: Termination::Completed,
        decisions: Vec::new(),
        submit_nanos: Vec::new(),
        total: Duration::ZERO,
        close: Duration::ZERO,
        apply: Duration::ZERO,
        cpu_seconds: 0.0,
        closes: 0,
        entries: 0,
        bytes: 0,
    };
    let settle = |strategy: &mut dyn Strategy, measured: &mut Measured| {
        let close_start = Instant::now();
        let Some(artifact) = strategy.close() else {
            return true;
        };
        let apply_start = Instant::now();
        let applied = strategy.apply(&artifact).is_ok();
        measured.apply += apply_start.elapsed();
        measured.close += apply_start - close_start;
        measured.closes += 1;
        measured.entries += artifact.entries() as u64;
        measured.bytes += artifact.encoded_len() as u64;
        applied
    };

    let cpu_start = process_cpu_seconds();
    let start = Instant::now();
    let mut index: usize = 0;
    if workers > 1 && verify_batch == 1 && parallel_submit {
        let mut next_safety_check = SAFETY_CHECK_INTERVAL;
        while index < trace.len() {
            let remaining_in_close = batch_size.saturating_sub(strategy.pending()).max(1);
            let chunk_len = (workers as usize)
                .min(remaining_in_close)
                .min(trace.len() - index);
            let chunk = &trace[index..index + chunk_len];
            // Every payment in a parallel chunk is billed the chunk's wall time.
            let chunk_start = Instant::now();
            let chunk_decisions = strategy.submit_chunk(chunk);
            let chunk_nanos = chunk_start.elapsed().as_nanos() as u64;
            for decision in chunk_decisions {
                submit_nanos.push(chunk_nanos);
                decisions.push(decision);
            }
            if strategy.pending() >= batch_size && !settle(strategy, &mut measured) {
                measured.termination = Termination::CorrectnessFailure;
                break;
            }
            index += chunk_len;
            if index >= next_safety_check {
                next_safety_check = index + SAFETY_CHECK_INTERVAL;
                if watchdog.over_limit() {
                    measured.termination = Termination::MemoryLimit;
                    break;
                }
                if start.elapsed() > max_run {
                    measured.termination = Termination::TimeLimit;
                    break;
                }
            }
        }
    } else {
        'groups: for group in trace.chunks(verify_batch) {
            // Latency of every payment in a group counts from the start of the group's check.
            let group_start = Instant::now();
            let verified = if verify_batch > 1 {
                strategy.verify_many(group)
            } else {
                None
            };
            for (position, payment) in group.iter().enumerate() {
                let decision = match &verified {
                    Some(verified) => strategy.submit_verified(payment, verified[position]),
                    None => strategy.submit(payment),
                };
                submit_nanos.push(group_start.elapsed().as_nanos() as u64);
                decisions.push(decision);
                if strategy.pending() >= batch_size && !settle(strategy, &mut measured) {
                    measured.termination = Termination::CorrectnessFailure;
                    break 'groups;
                }
                if index.is_multiple_of(SAFETY_CHECK_INTERVAL) {
                    if watchdog.over_limit() {
                        measured.termination = Termination::MemoryLimit;
                        break 'groups;
                    }
                    if start.elapsed() > max_run {
                        measured.termination = Termination::TimeLimit;
                        break 'groups;
                    }
                }
                index += 1;
            }
        }
    }
    if measured.termination == Termination::Completed && !settle(strategy, &mut measured) {
        measured.termination = Termination::CorrectnessFailure;
    }
    measured.total = start.elapsed();
    measured.cpu_seconds = process_cpu_seconds() - cpu_start;
    measured.decisions = decisions;
    measured.submit_nanos = submit_nanos;
    measured
}

/// Checks a completed run against the reference outside the measured interval.
fn matches_reference(strategy: &dyn Strategy, decisions: &[Decision], reference: &Run) -> bool {
    decisions.len() == reference.manifest.len()
        && decisions
            .iter()
            .zip(&reference.manifest)
            .all(|(decision, entry)| *decision == entry.decision)
        && strategy.pending() == 0
        && hash_balances(strategy.settled_balances()) == reference.final_hash
}

pub struct ScenarioInput {
    pub name: String,
    pub scenario: Scenario,
    pub trace: Vec<Payment>,
    pub reference: Run,
}

impl ScenarioInput {
    /// Builds the trace once and the reference run from it, outside any measured interval.
    pub fn prepare(name: String, scenario: Scenario) -> Self {
        let trace: Vec<Payment> = TraceGenerator::new(&scenario).collect();
        let reference = payments_core::run(&scenario);
        Self {
            name,
            scenario,
            trace,
            reference,
        }
    }
}

/// Runs warm-ups and measured repetitions for one scenario, with strategy order reshuffled
/// every repetition. Stops early after a safety stop.
pub fn run_scenario(
    config: &BenchConfig,
    input: &ScenarioInput,
    environment: &Environment,
    watchdog: &Watchdog,
    mut on_record: impl FnMut(&Record),
) -> Vec<Record> {
    let mut strategies = strategy::all(&input.scenario);
    // The simulated senders sign every request here, before any measured interval.
    let decisions: Vec<Decision> = input
        .reference
        .manifest
        .iter()
        .map(|entry| entry.decision)
        .collect();
    if config.gateway_model {
        strategies.push(Box::new(GatewayModel::new(
            &input.scenario,
            &input.trace,
            &decisions,
        )));
    }
    if config.bajillion {
        strategies.push(Box::new(BajillionPartial::new(
            &input.scenario,
            &input.trace,
            &decisions,
            config.batch_size,
        )));
    }
    let max_run = Duration::from_secs_f64(config.limits.max_run_seconds);
    let mut order_rng = ChaCha8Rng::seed_from_u64(config.order_seed ^ input.scenario.seed);
    let mut records = Vec::new();

    for round in 0..config.warmups + config.repetitions {
        let mut order: Vec<(usize, usize, u32)> = (0..strategies.len())
            .flat_map(|strategy_index| {
                let grouped = strategies[strategy_index].verify_many(&[]).is_some();
                config
                    .verify_batches
                    .iter()
                    .filter(move |verify_batch| grouped || **verify_batch == 1)
                    .flat_map(move |verify_batch| {
                        config
                            .workers
                            .iter()
                            .filter(move |workers| *verify_batch == 1 || **workers == 1)
                            .map(move |workers| (strategy_index, *verify_batch, *workers))
                    })
            })
            .collect();
        order.shuffle(&mut order_rng);
        for (order_index, (strategy_index, verify_batch, workers)) in order.into_iter().enumerate()
        {
            let strategy = strategies[strategy_index].as_mut();
            strategy.set_workers(workers);
            watchdog.take_peak_rss();
            let mut measured = measure(
                strategy,
                &input.trace,
                config.batch_size,
                verify_batch,
                workers,
                config.parallel_submit,
                watchdog,
                max_run,
            );
            let peak_rss_bytes = watchdog.take_peak_rss();
            if measured.termination == Termination::Completed
                && !matches_reference(strategy, &measured.decisions, &input.reference)
            {
                measured.termination = Termination::CorrectnessFailure;
            }
            let stopped = matches!(
                measured.termination,
                Termination::MemoryLimit | Termination::TimeLimit
            );
            if round >= config.warmups || measured.termination != Termination::Completed {
                let record = build_record(
                    config,
                    input,
                    environment,
                    strategy,
                    verify_batch,
                    workers,
                    round.saturating_sub(config.warmups),
                    order_index,
                    peak_rss_bytes,
                    measured,
                );
                on_record(&record);
                records.push(record);
            }
            if stopped {
                return records;
            }
        }
    }
    records
}

#[allow(clippy::too_many_arguments)]
fn build_record(
    config: &BenchConfig,
    input: &ScenarioInput,
    environment: &Environment,
    strategy: &dyn Strategy,
    verify_batch: usize,
    workers: u32,
    repetition: u32,
    order_index: usize,
    peak_rss_bytes: u64,
    mut measured: Measured,
) -> Record {
    let accepted = measured
        .decisions
        .iter()
        .filter(|decision| **decision == Decision::Accepted)
        .count() as u64;
    let rejected = measured.decisions.len() as u64 - accepted;
    measured.submit_nanos.sort_unstable();
    // Grouped or parallel-worker latencies overlap, so their sum is not time spent; use the run
    // minus settlement.
    let submit_seconds = if verify_batch > 1 || (workers > 1 && config.parallel_submit) {
        (measured.total - measured.close - measured.apply).as_secs_f64()
    } else {
        measured.submit_nanos.iter().sum::<u64>() as f64 / 1e9
    };
    let settles_on_submit = measured.closes == 0;
    // A strategy without a close step settles one full payment record per accepted payment.
    let (entries, bytes) = if settles_on_submit {
        (accepted, accepted * PAYMENT_BYTES)
    } else {
        (measured.entries, measured.bytes)
    };
    let settlement_seconds = (measured.close + measured.apply).as_secs_f64();
    let scenario = &input.scenario;
    Record {
        bench: config.name.clone(),
        scenario: input.name.clone(),
        strategy: strategy.name(),
        repetition,
        order_index,
        termination: measured.termination,
        valid: measured.termination == Termination::Completed,
        seed: scenario.seed,
        workload: serde_json::to_string(&scenario.workload).unwrap_or_default(),
        accounts: scenario.accounts,
        payments: scenario.payments,
        batch_size: config.batch_size,
        verify_batch,
        workers,
        storage: "memory",
        accepted,
        rejected,
        total_seconds: measured.total.as_secs_f64(),
        submit_seconds,
        close_seconds: measured.close.as_secs_f64(),
        apply_seconds: measured.apply.as_secs_f64(),
        submit_p50_us: percentile_us(&measured.submit_nanos, 0.50),
        submit_p95_us: percentile_us(&measured.submit_nanos, 0.95),
        submit_p99_us: percentile_us(&measured.submit_nanos, 0.99),
        completion_payments_per_second: ratio(accepted as f64, measured.total.as_secs_f64()),
        settlement_payments_per_second: (!settles_on_submit)
            .then(|| ratio(accepted as f64, settlement_seconds)),
        cpu_seconds: measured.cpu_seconds,
        cpu_seconds_per_million_accepted: ratio(measured.cpu_seconds * 1e6, accepted as f64),
        peak_rss_bytes,
        closes: measured.closes,
        settlement_entries: entries,
        settlement_bytes: bytes,
        settlement_bytes_per_accepted: ratio(bytes as f64, accepted as f64),
        entry_compression: ratio(accepted as f64, entries as f64),
        byte_compression: ratio((accepted * PAYMENT_BYTES) as f64, bytes as f64),
        signature_verifications: measured.decisions.len() as u64,
        trace_checksum: payments_core_hex(&input.reference.trace_checksum),
        final_hash: payments_core_hex(&hash_balances(strategy.settled_balances())),
        environment: environment.clone(),
    }
}

fn payments_core_hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Limits;

    fn config() -> BenchConfig {
        BenchConfig {
            name: "test".to_string(),
            scenarios: Vec::new(),
            bajillion: false,
            gateway_model: false,
            verify_batches: vec![1, 16],
            workers: vec![1],
            batch_size: 50,
            parallel_submit: true,
            warmups: 1,
            repetitions: 2,
            order_seed: 3,
            limits: Limits::default(),
        }
    }

    fn input() -> ScenarioInput {
        let mut scenario = Scenario::new(5, 500);
        scenario.accounts = 20;
        ScenarioInput::prepare("tiny".to_string(), scenario)
    }

    #[test]
    fn every_measured_run_is_valid_and_matches_the_reference() {
        let (config, input) = (config(), input());
        let watchdog = Watchdog::start(u64::MAX, Duration::from_millis(10));
        let records = run_scenario(&config, &input, &Environment::capture(), &watchdog, |_| {});
        assert_eq!(records.len(), 12);
        assert_eq!(records.iter().filter(|r| r.verify_batch == 16).count(), 6);
        for record in &records {
            assert!(record.valid, "{} was invalid", record.strategy);
            assert_eq!(record.accepted, input.reference.counts.accepted);
            assert_eq!(record.accepted + record.rejected, 500);
            assert_eq!(record.signature_verifications, 500);
            assert!(record.total_seconds >= record.submit_seconds);
        }
        let individual = records.iter().find(|r| r.strategy == "individual").unwrap();
        assert_eq!(individual.entry_compression, 1.0);
        assert_eq!(individual.byte_compression, 1.0);
        assert!(individual.settlement_payments_per_second.is_none());
        let batch = records
            .iter()
            .find(|r| r.strategy == "ordered-batch")
            .unwrap();
        assert_eq!(batch.entry_compression, 1.0);
        let net = records
            .iter()
            .find(|r| r.strategy == "net-clearing")
            .unwrap();
        assert!(net.entry_compression > 1.0);
        assert!(net.byte_compression > 1.0);
    }

    #[test]
    fn a_wrong_reference_marks_the_run_as_a_correctness_failure() {
        let (config, mut input) = (config(), input());
        input.reference.final_hash = [0; 32];
        let watchdog = Watchdog::start(u64::MAX, Duration::from_millis(10));
        let records = run_scenario(&config, &input, &Environment::capture(), &watchdog, |_| {});
        assert!(!records.is_empty());
        assert!(records
            .iter()
            .all(|record| record.termination == Termination::CorrectnessFailure && !record.valid));
    }

    #[test]
    fn the_time_limit_stops_the_scenario() {
        let (mut config, input) = (config(), input());
        config.limits.max_run_seconds = 1e-9;
        let watchdog = Watchdog::start(u64::MAX, Duration::from_millis(10));
        let records = run_scenario(&config, &input, &Environment::capture(), &watchdog, |_| {});
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].termination, Termination::TimeLimit);
    }

    #[test]
    fn the_memory_limit_stops_the_scenario() {
        let (config, input) = (config(), input());
        let watchdog = Watchdog::start(1, Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(100));
        let records = run_scenario(&config, &input, &Environment::capture(), &watchdog, |_| {});
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].termination, Termination::MemoryLimit);
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let nanos: Vec<u64> = (1..=100).map(|value| value * 1_000).collect();
        assert_eq!(percentile_us(&nanos, 0.50), 50.0);
        assert_eq!(percentile_us(&nanos, 0.99), 99.0);
        assert_eq!(percentile_us(&[], 0.99), 0.0);
    }
}
