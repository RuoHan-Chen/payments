//! Open-loop saturation: payments arrive on a fixed schedule whether or not the strategy keeps
//! up, and latency is measured from each payment's scheduled time.

use crate::config::Limits;
use crate::environment::Environment;
use crate::finite::process_cpu_seconds;
use crate::watchdog::Watchdog;
use payments_commonware::BajillionPartial;
use payments_core::strategy::{self, Strategy};
use payments_core::{Decision, Payment, ReferenceLedger, Scenario, TraceGenerator};
use payments_gateway_model::GatewayModel;
use rand::seq::SliceRandom;
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Instant;

const SCREENING_ATTEMPTS: u32 = 2;
const RATE_MERGE_FRACTION: f64 = 0.05;
const SAFETY_CHECK_INTERVAL: usize = 1_024;
/// The design's minimum number of queue samples in the final window.
const MIN_FINAL_SAMPLES: usize = 20;
/// The design's bound on the final queue as a fraction of the work offered in the window.
const MAX_FINAL_QUEUE_FRACTION: f64 = 0.01;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Phase {
    pub warmup_seconds: f64,
    pub measure_seconds: f64,
}

impl Phase {
    fn total_seconds(&self) -> f64 {
        self.warmup_seconds + self.measure_seconds
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaturationConfig {
    pub name: String,
    /// Supplies the seed, accounts and workload. Its payment count is replaced by the stream
    /// length the search needs.
    pub scenario: PathBuf,
    /// Run the three baseline strategies.
    #[serde(default = "enabled")]
    pub baselines: bool,
    /// Also run the partial Bajillion adapter (partial native-guarantee, no QMDB).
    #[serde(default)]
    pub bajillion: bool,
    /// Also run the local model of Circle Gateway's mechanism. It is not Circle Gateway.
    #[serde(default)]
    pub gateway_model: bool,
    pub batch_size: usize,
    pub p99_limit_ms: f64,
    pub queue_sample_interval_ms: u64,
    /// Share of the measured interval, at its end, used for the queue-slope test.
    pub final_window_fraction: f64,
    /// Queue growth, as a fraction of the offered rate, that the upper bound of the slope
    /// interval may reach. Zero is the design's literal rule.
    pub queue_slope_tolerance: f64,
    pub screening: Phase,
    pub confirmed: Phase,
    pub confirmed_repetitions: u32,
    /// Confirmed rates, as fractions of each strategy's screening knee.
    pub confirm_fractions: Vec<f64>,
    pub bisection_steps: u32,
    /// Closed-loop payments used to size the search.
    pub calibration_payments: u64,
    /// Highest offered rate, as a multiple of the calibrated closed-loop rate.
    pub headroom: f64,
    #[serde(default)]
    pub order_seed: u64,
    #[serde(default)]
    pub limits: Limits,
}

fn enabled() -> bool {
    true
}

impl SaturationConfig {
    /// The strategies this configuration selects, built over the whole stream.
    pub fn strategies(&self, stream: &Stream) -> Vec<Box<dyn Strategy>> {
        let mut strategies = if self.baselines {
            strategy::all(&stream.scenario)
        } else {
            Vec::new()
        };
        if self.gateway_model {
            strategies.push(Box::new(GatewayModel::new(
                &stream.scenario,
                &stream.payments,
                &stream.decisions,
            )));
        }
        if self.bajillion {
            strategies.push(Box::new(BajillionPartial::new(
                &stream.scenario,
                &stream.payments,
                &stream.decisions,
                self.batch_size,
            )));
        }
        strategies
    }

    pub fn load(path: &Path) -> Result<Self, Box<dyn Error>> {
        let config: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), Box<dyn Error>> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        for phase in [self.screening, self.confirmed] {
            if !positive(phase.warmup_seconds)
                || !positive(phase.measure_seconds)
                || phase.total_seconds() > self.limits.max_run_seconds
            {
                return Err("phase durations must be positive and within max_run_seconds".into());
            }
            let window_ms = phase.measure_seconds * self.final_window_fraction * 1e3;
            if window_ms / (self.queue_sample_interval_ms as f64) < MIN_FINAL_SAMPLES as f64 {
                return Err("the final window must hold at least 20 queue samples".into());
            }
        }
        if self.batch_size == 0
            || self.queue_sample_interval_ms == 0
            || self.confirmed_repetitions == 0
            || self.calibration_payments == 0
            || self.confirm_fractions.is_empty()
        {
            return Err("counts and intervals must be positive".into());
        }
        let in_range = positive(self.p99_limit_ms)
            && positive(self.final_window_fraction)
            && self.final_window_fraction <= 1.0
            && (0.0..1.0).contains(&self.queue_slope_tolerance)
            && self.headroom > 1.0
            && self.headroom <= 4.0
            && self
                .confirm_fractions
                .iter()
                .all(|fraction| positive(*fraction) && *fraction <= 1.5);
        if !in_range {
            return Err("a limit, fraction or headroom is out of range".into());
        }
        Ok(())
    }

    pub fn load_scenario(&self, config_path: &Path) -> Result<Scenario, Box<dyn Error>> {
        let base = config_path.parent().unwrap_or(Path::new("."));
        Ok(Scenario::load(base.join(&self.scenario))?)
    }
}

/// The payment stream and the reference decision for each position.
pub struct Stream {
    pub scenario: Scenario,
    pub payments: Vec<Payment>,
    pub decisions: Vec<Decision>,
}

impl Stream {
    /// Generates `length` payments and their reference decisions. A shorter stream from the
    /// same scenario is a prefix of a longer one.
    pub fn generate(scenario: &Scenario, length: u64) -> Self {
        let mut scenario = scenario.clone();
        scenario.payments = length;
        let payments: Vec<Payment> = TraceGenerator::new(&scenario).collect();
        let mut ledger = ReferenceLedger::new(&scenario);
        let decisions = payments
            .iter()
            .map(|payment| ledger.apply(payment))
            .collect();
        Self {
            scenario,
            payments,
            decisions,
        }
    }

    /// Balances after the accepted payments among the first `processed`, without signatures.
    fn balances_after(&self, processed: usize) -> Vec<u64> {
        let mut balances = vec![self.scenario.initial_balance; self.scenario.accounts as usize];
        for (payment, decision) in self.payments[..processed].iter().zip(&self.decisions) {
            if *decision == Decision::Accepted {
                balances[payment.payer as usize] -= payment.amount;
                balances[payment.payee as usize] += payment.amount;
            }
        }
        balances
    }
}

/// Closed-loop accepted-or-rejected payments per second for the individual strategy.
pub fn calibrate(stream: &Stream) -> f64 {
    let mut strategies = strategy::all(&stream.scenario);
    let strategy = strategies[0].as_mut();
    let start = Instant::now();
    for payment in &stream.payments {
        strategy.submit(payment);
    }
    stream.payments.len() as f64 / start.elapsed().as_secs_f64()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Termination {
    Completed,
    CorrectnessFailure,
    MemoryLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseKind {
    Screening,
    Confirmed,
}

/// One offered-load point for one strategy.
#[derive(Clone, Debug, Serialize)]
pub struct PointRecord {
    pub bench: String,
    pub scenario: String,
    pub strategy: &'static str,
    pub phase: PhaseKind,
    pub repetition: u32,
    pub order_index: usize,
    pub termination: Termination,
    /// All criteria below hold. Only confirmed points count as sustainable throughput.
    pub sustainable: bool,
    pub offered_rate: f64,
    pub warmup_seconds: f64,
    pub measure_seconds: f64,
    pub seed: u64,
    pub accounts: u32,
    pub batch_size: usize,
    pub workers: u32,
    pub storage: &'static str,
    pub stream_length: u64,
    pub calibrated_rate: f64,
    /// Payments scheduled inside the measured interval.
    pub offered_in_window: u64,
    /// Of those, payments acknowledged before the interval ended.
    pub acknowledged_in_window: u64,
    pub accepted_in_window: u64,
    pub accepted_per_second: f64,
    /// Latency from scheduled time to acknowledgment. Empty when too many payments were
    /// still queued at the end for the percentile to exist.
    pub latency_p50_ms: Option<f64>,
    pub latency_p95_ms: Option<f64>,
    pub latency_p99_ms: Option<f64>,
    pub latency_max_ms: Option<f64>,
    pub p99_limit_ms: f64,
    pub final_queue_depth: u64,
    pub final_queue_fraction: f64,
    pub max_queue_depth: u64,
    pub final_window_samples: usize,
    /// Least-squares queue growth over the final window, in payments per second.
    pub queue_slope: Option<f64>,
    pub queue_slope_upper_95: Option<f64>,
    pub queue_slope_limit: f64,
    pub pass_correctness: bool,
    pub pass_p99: bool,
    pub pass_final_queue: bool,
    pub pass_queue_slope: bool,
    /// The slope test with no tolerance, as the design states it.
    pub pass_queue_slope_strict: bool,
    pub closes: u64,
    pub cpu_seconds: f64,
    pub peak_rss_bytes: u64,
    #[serde(flatten)]
    pub environment: Environment,
}

/// One queue-depth sample from a confirmed point.
#[derive(Clone, Debug, Serialize)]
pub struct QueueSample {
    pub strategy: &'static str,
    pub offered_rate: f64,
    pub repetition: u32,
    pub seconds: f64,
    pub depth: u64,
}

struct Observed {
    termination: Termination,
    processed: usize,
    offered_total: usize,
    first_measured: usize,
    /// Sorted latencies of acknowledged payments scheduled in the measured interval.
    latencies_ns: Vec<u64>,
    accepted_in_window: u64,
    /// Seconds since the start and queue depth.
    samples: Vec<(f64, u64)>,
    closes: u64,
    cpu_seconds: f64,
    settled_matches: bool,
}

fn settle(strategy: &mut dyn Strategy, closes: &mut u64) -> bool {
    match strategy.close() {
        Some(artifact) => {
            *closes += 1;
            strategy.apply(&artifact).is_ok()
        }
        None => true,
    }
}

fn observe(
    strategy: &mut dyn Strategy,
    stream: &Stream,
    rate: f64,
    phase: Phase,
    config: &SaturationConfig,
    watchdog: &Watchdog,
) -> Observed {
    strategy.reset();
    let interval_ns = 1e9 / rate;
    let scheduled_ns = |index: usize| (index as f64 * interval_ns) as u64;
    let warmup_ns = (phase.warmup_seconds * 1e9) as u64;
    let end_ns = (phase.total_seconds() * 1e9) as u64;
    let offered_total = ((rate * phase.total_seconds()).ceil() as usize).min(stream.payments.len());
    let first_measured = ((rate * phase.warmup_seconds).ceil() as usize).min(offered_total);
    let sample_interval_ns = config.queue_sample_interval_ms * 1_000_000;

    let mut observed = Observed {
        termination: Termination::Completed,
        processed: 0,
        offered_total,
        first_measured,
        latencies_ns: Vec::with_capacity(offered_total - first_measured),
        accepted_in_window: 0,
        samples: Vec::new(),
        closes: 0,
        cpu_seconds: 0.0,
        settled_matches: false,
    };
    let mut next_sample_ns = warmup_ns;
    let cpu_start = process_cpu_seconds();
    let start = Instant::now();
    loop {
        let now_ns = start.elapsed().as_nanos() as u64;
        if now_ns >= end_ns {
            break;
        }
        if now_ns >= next_sample_ns {
            let arrived = ((now_ns as f64 / interval_ns) as usize + 1).min(offered_total);
            let depth = arrived.saturating_sub(observed.processed) as u64;
            observed.samples.push((now_ns as f64 / 1e9, depth));
            next_sample_ns += sample_interval_ns;
        }
        let index = observed.processed;
        if index >= offered_total || scheduled_ns(index) > now_ns {
            std::hint::spin_loop();
            continue;
        }
        let decision = strategy.submit(&stream.payments[index]);
        let acknowledged_ns = start.elapsed().as_nanos() as u64;
        if decision != stream.decisions[index] {
            observed.termination = Termination::CorrectnessFailure;
            break;
        }
        if index >= first_measured && acknowledged_ns < end_ns {
            observed
                .latencies_ns
                .push(acknowledged_ns - scheduled_ns(index));
            observed.accepted_in_window += u64::from(decision == Decision::Accepted);
        }
        observed.processed += 1;
        if strategy.pending() >= config.batch_size && !settle(strategy, &mut observed.closes) {
            observed.termination = Termination::CorrectnessFailure;
            break;
        }
        if index.is_multiple_of(SAFETY_CHECK_INTERVAL) && watchdog.over_limit() {
            observed.termination = Termination::MemoryLimit;
            break;
        }
    }
    observed.cpu_seconds = process_cpu_seconds() - cpu_start;
    // The last partial batch settles outside the measured interval, for the state check only.
    observed.settled_matches = observed.termination == Termination::Completed
        && settle(strategy, &mut observed.closes)
        && strategy.settled_balances() == stream.balances_after(observed.processed).as_slice();
    if observed.termination == Termination::Completed && !observed.settled_matches {
        observed.termination = Termination::CorrectnessFailure;
    }
    observed.latencies_ns.sort_unstable();
    observed
}

/// Nearest-rank percentile over `population` payments, of which only `sorted` finished.
/// Unfinished payments count as slower than every finished one.
fn censored_percentile_ms(sorted: &[u64], population: usize, quantile: f64) -> Option<f64> {
    if population == 0 {
        return None;
    }
    let rank = ((quantile * population as f64).ceil() as usize).clamp(1, population);
    sorted.get(rank - 1).map(|nanos| *nanos as f64 / 1e6)
}

/// Two-sided 95% Student t critical value (Cornish-Fisher expansion; within 0.5% for 18 or
/// more degrees of freedom).
fn t_critical_95(degrees_of_freedom: usize) -> f64 {
    const Z: f64 = 1.959_964;
    Z + (Z * Z * Z + Z) / (4.0 * degrees_of_freedom as f64)
}

/// Least-squares slope and the upper bound of its 95% interval.
fn slope_with_upper_bound(samples: &[(f64, u64)]) -> Option<(f64, f64)> {
    let count = samples.len();
    if count < 3 {
        return None;
    }
    let n = count as f64;
    let mean_x = samples.iter().map(|(x, _)| x).sum::<f64>() / n;
    let mean_y = samples.iter().map(|(_, y)| *y as f64).sum::<f64>() / n;
    let sxx: f64 = samples.iter().map(|(x, _)| (x - mean_x).powi(2)).sum();
    if sxx <= 0.0 {
        return None;
    }
    let sxy: f64 = samples
        .iter()
        .map(|(x, y)| (x - mean_x) * (*y as f64 - mean_y))
        .sum();
    let slope = sxy / sxx;
    let residual: f64 = samples
        .iter()
        .map(|(x, y)| (*y as f64 - mean_y - slope * (x - mean_x)).powi(2))
        .sum();
    let standard_error = (residual / (n - 2.0) / sxx).sqrt();
    Some((slope, slope + t_critical_95(count - 2) * standard_error))
}

pub struct Search<'a> {
    pub config: &'a SaturationConfig,
    pub scenario_name: &'a str,
    pub stream: &'a Stream,
    pub calibrated_rate: f64,
    pub environment: &'a Environment,
    pub watchdog: &'a Watchdog,
}

impl Search<'_> {
    /// Highest rate the stream can supply for the longest phase, capped by the headroom.
    pub fn max_rate(&self) -> f64 {
        let longest = self
            .config
            .screening
            .total_seconds()
            .max(self.config.confirmed.total_seconds());
        (self.calibrated_rate * self.config.headroom)
            .min(self.stream.payments.len() as f64 / longest)
            .floor()
    }

    pub fn point(
        &self,
        strategy: &mut dyn Strategy,
        kind: PhaseKind,
        rate: f64,
        repetition: u32,
        order_index: usize,
    ) -> (PointRecord, Vec<QueueSample>) {
        let config = self.config;
        let phase = match kind {
            PhaseKind::Screening => config.screening,
            PhaseKind::Confirmed => config.confirmed,
        };
        self.watchdog.take_peak_rss();
        let observed = observe(strategy, self.stream, rate, phase, config, self.watchdog);
        let peak_rss_bytes = self.watchdog.take_peak_rss();

        let offered_in_window = observed.offered_total - observed.first_measured;
        let percentile =
            |quantile| censored_percentile_ms(&observed.latencies_ns, offered_in_window, quantile);
        let latency_p99_ms = percentile(0.99);
        let final_queue_depth = (observed.offered_total - observed.processed) as u64;
        let final_queue_fraction = final_queue_depth as f64 / offered_in_window.max(1) as f64;
        let window_start =
            phase.total_seconds() - phase.measure_seconds * config.final_window_fraction;
        let window: Vec<(f64, u64)> = observed
            .samples
            .iter()
            .copied()
            .filter(|(seconds, _)| *seconds >= window_start)
            .collect();
        let slope = slope_with_upper_bound(&window).filter(|_| window.len() >= MIN_FINAL_SAMPLES);
        let queue_slope_limit = config.queue_slope_tolerance * rate;
        let slope_passes = |limit: f64| slope.is_some_and(|(_, upper)| upper <= limit);

        let pass_correctness = observed.termination == Termination::Completed;
        let pass_p99 = latency_p99_ms.is_some_and(|p99| p99 <= config.p99_limit_ms);
        let pass_final_queue = final_queue_fraction <= MAX_FINAL_QUEUE_FRACTION;
        let pass_queue_slope = slope_passes(queue_slope_limit);
        let record = PointRecord {
            bench: config.name.clone(),
            scenario: self.scenario_name.to_string(),
            strategy: strategy.name(),
            phase: kind,
            repetition,
            order_index,
            termination: observed.termination,
            sustainable: pass_correctness && pass_p99 && pass_final_queue && pass_queue_slope,
            offered_rate: rate,
            warmup_seconds: phase.warmup_seconds,
            measure_seconds: phase.measure_seconds,
            seed: self.stream.scenario.seed,
            accounts: self.stream.scenario.accounts,
            batch_size: config.batch_size,
            workers: 1,
            storage: "memory",
            stream_length: self.stream.payments.len() as u64,
            calibrated_rate: self.calibrated_rate,
            offered_in_window: offered_in_window as u64,
            acknowledged_in_window: observed.latencies_ns.len() as u64,
            accepted_in_window: observed.accepted_in_window,
            accepted_per_second: observed.accepted_in_window as f64 / phase.measure_seconds,
            latency_p50_ms: percentile(0.50),
            latency_p95_ms: percentile(0.95),
            latency_p99_ms,
            latency_max_ms: percentile(1.0),
            p99_limit_ms: config.p99_limit_ms,
            final_queue_depth,
            final_queue_fraction,
            max_queue_depth: observed
                .samples
                .iter()
                .map(|(_, depth)| *depth)
                .max()
                .unwrap_or(0),
            final_window_samples: window.len(),
            queue_slope: slope.map(|(slope, _)| slope),
            queue_slope_upper_95: slope.map(|(_, upper)| upper),
            queue_slope_limit,
            pass_correctness,
            pass_p99,
            pass_final_queue,
            pass_queue_slope,
            pass_queue_slope_strict: slope_passes(0.0),
            closes: observed.closes,
            cpu_seconds: observed.cpu_seconds,
            peak_rss_bytes,
            environment: self.environment.clone(),
        };
        let samples = observed
            .samples
            .iter()
            .map(|(seconds, depth)| QueueSample {
                strategy: record.strategy,
                offered_rate: rate,
                repetition,
                seconds: *seconds,
                depth: *depth,
            })
            .collect();
        (record, samples)
    }

    /// Doubles the offered rate until a screening point fails, then bisects geometrically.
    /// Returns the highest passing rate, if any.
    pub fn screen(
        &self,
        strategy: &mut dyn Strategy,
        records: &mut Vec<PointRecord>,
        mut on_record: impl FnMut(&PointRecord),
    ) -> Option<f64> {
        let max_rate = self.max_rate();
        let mut try_rate = |rate: f64, records: &mut Vec<PointRecord>| {
            // A short screening window fails on one scheduler stall, so a failing rate is
            // tried once more and fails only if both attempts fail.
            let mut outcome = (false, Termination::Completed);
            for attempt in 0..SCREENING_ATTEMPTS {
                let (record, _) = self.point(strategy, PhaseKind::Screening, rate, attempt, 0);
                on_record(&record);
                outcome = (record.sustainable, record.termination);
                records.push(record);
                if outcome.0 || outcome.1 != Termination::Completed {
                    break;
                }
            }
            outcome
        };
        let mut pass = None;
        let mut fail = None;
        let mut rate = (max_rate / 32.0).floor().max(1.0);
        loop {
            let (sustainable, termination) = try_rate(rate, records);
            if termination != Termination::Completed {
                return None;
            }
            if !sustainable {
                fail = Some(rate);
                break;
            }
            pass = Some(rate);
            if rate >= max_rate {
                break;
            }
            rate = (rate * 2.0).min(max_rate);
        }
        if let (Some(mut low), Some(mut high)) = (pass, fail) {
            for _ in 0..self.config.bisection_steps {
                let middle = (low * high).sqrt().round();
                if middle <= low || middle >= high {
                    break;
                }
                let (sustainable, termination) = try_rate(middle, records);
                if termination != Termination::Completed {
                    return None;
                }
                if sustainable {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            pass = Some(low);
        }
        pass
    }

    /// Runs every confirmed rate for every strategy, in a fresh random order each repetition,
    /// so all strategies see the same rates and stream.
    pub fn confirm(
        &self,
        strategies: &mut [Box<dyn Strategy>],
        rates: &[f64],
        records: &mut Vec<PointRecord>,
        samples: &mut Vec<QueueSample>,
        mut on_record: impl FnMut(&PointRecord),
    ) -> bool {
        let mut order_rng =
            ChaCha8Rng::seed_from_u64(self.config.order_seed ^ self.stream.scenario.seed);
        for repetition in 0..self.config.confirmed_repetitions {
            let mut order: Vec<(usize, f64)> = (0..strategies.len())
                .flat_map(|index| rates.iter().map(move |rate| (index, *rate)))
                .collect();
            order.shuffle(&mut order_rng);
            for (order_index, (strategy_index, rate)) in order.into_iter().enumerate() {
                let (record, point_samples) = self.point(
                    strategies[strategy_index].as_mut(),
                    PhaseKind::Confirmed,
                    rate,
                    repetition,
                    order_index,
                );
                on_record(&record);
                let completed = record.termination == Termination::Completed;
                records.push(record);
                samples.extend(point_samples);
                if !completed {
                    return false;
                }
            }
        }
        true
    }
}

/// The confirmed rates: each knee scaled by each fraction, capped and sorted. A rate within
/// `RATE_MERGE_FRACTION` of the previous kept rate is dropped, so knees that differ only by
/// screening noise do not multiply the confirmed points.
pub fn confirmed_rates(knees: &[f64], fractions: &[f64], max_rate: f64) -> Vec<f64> {
    let mut rates: Vec<f64> = knees
        .iter()
        .flat_map(|knee| {
            fractions
                .iter()
                .map(move |fraction| (knee * fraction).round())
        })
        .map(|rate| rate.clamp(1.0, max_rate))
        .collect();
    rates.sort_by(f64::total_cmp);
    let mut kept: Vec<f64> = Vec::new();
    for rate in rates {
        if kept
            .last()
            .is_none_or(|last| rate > last * (1.0 + RATE_MERGE_FRACTION))
        {
            kept.push(rate);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn config() -> SaturationConfig {
        SaturationConfig {
            baselines: true,
            bajillion: true,
            gateway_model: true,
            name: "test".to_string(),
            scenario: PathBuf::new(),
            batch_size: 50,
            p99_limit_ms: 20.0,
            queue_sample_interval_ms: 5,
            final_window_fraction: 0.5,
            queue_slope_tolerance: 0.01,
            screening: Phase {
                warmup_seconds: 0.1,
                measure_seconds: 0.4,
            },
            confirmed: Phase {
                warmup_seconds: 0.1,
                measure_seconds: 0.4,
            },
            confirmed_repetitions: 1,
            confirm_fractions: vec![0.5],
            bisection_steps: 1,
            calibration_payments: 500,
            headroom: 1.5,
            order_seed: 0,
            limits: Limits::default(),
        }
    }

    fn stream(length: u64) -> Stream {
        let mut scenario = Scenario::new(9, length);
        scenario.accounts = 50;
        Stream::generate(&scenario, length)
    }

    #[test]
    fn a_shorter_stream_is_a_prefix_of_a_longer_one() {
        let (short, long) = (stream(200), stream(500));
        assert_eq!(short.payments[..], long.payments[..200]);
        assert_eq!(short.decisions[..], long.decisions[..200]);
    }

    #[test]
    fn a_light_load_is_sustainable_and_an_overload_is_not() {
        let config = config();
        config.validate().unwrap();
        let stream = stream(40_000);
        let environment = Environment::capture();
        let watchdog = Watchdog::start(u64::MAX, Duration::from_millis(10));
        let calibrated_rate = calibrate(&stream);
        let search = Search {
            config: &config,
            scenario_name: "tiny",
            stream: &stream,
            calibrated_rate,
            environment: &environment,
            watchdog: &watchdog,
        };
        for strategy in config.strategies(&stream).iter_mut() {
            let light = (calibrated_rate / 20.0).floor();
            let (record, samples) =
                search.point(strategy.as_mut(), PhaseKind::Confirmed, light, 0, 0);
            assert!(record.sustainable, "{record:?}");
            assert_eq!(record.offered_in_window, record.acknowledged_in_window);
            assert!(record.final_window_samples >= MIN_FINAL_SAMPLES);
            assert!(!samples.is_empty());

            let heavy = calibrated_rate * 3.0;
            let (record, _) = search.point(strategy.as_mut(), PhaseKind::Confirmed, heavy, 0, 0);
            assert_eq!(record.termination, Termination::Completed);
            assert!(record.pass_correctness);
            assert!(!record.sustainable);
            assert!(!record.pass_final_queue);
            assert!(record.latency_p99_ms.is_none());
        }
    }

    #[test]
    fn a_wrong_reference_decision_is_a_correctness_failure() {
        let config = config();
        let mut stream = stream(2_000);
        stream.decisions[10] = Decision::Rejected(payments_core::Reason::Malformed);
        let environment = Environment::capture();
        let watchdog = Watchdog::start(u64::MAX, Duration::from_millis(10));
        let search = Search {
            config: &config,
            scenario_name: "tiny",
            stream: &stream,
            calibrated_rate: 1_000.0,
            environment: &environment,
            watchdog: &watchdog,
        };
        let mut strategies = strategy::all(&stream.scenario);
        let (record, _) = search.point(strategies[0].as_mut(), PhaseKind::Screening, 1_000.0, 0, 0);
        assert_eq!(record.termination, Termination::CorrectnessFailure);
        assert!(!record.sustainable);
    }

    #[test]
    fn unfinished_payments_count_as_the_slowest() {
        let sorted = [1_000_000, 2_000_000, 3_000_000];
        assert_eq!(censored_percentile_ms(&sorted, 3, 0.5), Some(2.0));
        assert_eq!(censored_percentile_ms(&sorted, 4, 0.75), Some(3.0));
        assert_eq!(censored_percentile_ms(&sorted, 4, 0.99), None);
        assert_eq!(censored_percentile_ms(&[], 0, 0.99), None);
    }

    #[test]
    fn the_slope_interval_separates_growth_from_noise() {
        let growing: Vec<(f64, u64)> = (0..30).map(|i| (i as f64 * 0.1, 100 + i * 10)).collect();
        let (slope, upper) = slope_with_upper_bound(&growing).unwrap();
        assert!((slope - 100.0).abs() < 1e-6 && upper >= slope);

        let flat: Vec<(f64, u64)> = (0..30).map(|i| (i as f64 * 0.1, 5)).collect();
        assert_eq!(slope_with_upper_bound(&flat), Some((0.0, 0.0)));

        let noisy: Vec<(f64, u64)> = (0..30).map(|i| (i as f64 * 0.1, 5 + (i * 7) % 3)).collect();
        let (slope, upper) = slope_with_upper_bound(&noisy).unwrap();
        assert!(slope.abs() < 1.0 && upper > 0.0 && upper < 1.0);
    }

    #[test]
    fn confirmed_rates_are_shared_sorted_and_capped() {
        let rates = confirmed_rates(&[1_000.0, 1_000.0, 2_000.0], &[0.9, 1.0], 1_900.0);
        assert_eq!(rates, vec![900.0, 1_000.0, 1_800.0, 1_900.0]);
        let noisy = confirmed_rates(&[1_000.0, 1_020.0], &[0.5, 1.0], 5_000.0);
        assert_eq!(noisy, vec![500.0, 1_000.0]);
    }
}
