use payments_bench::environment::Environment;
use payments_bench::output::write_records;
use payments_bench::saturation::{
    calibrate, confirmed_rates, PointRecord, SaturationConfig, Search, Stream,
};
use payments_bench::watchdog::Watchdog;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "usage: saturation <saturation.toml> <output-directory>";
/// The scenario schema's payment cap.
const MAX_STREAM_LENGTH: f64 = 10_000_000.0;

fn main() -> ExitCode {
    match execute() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn log(record: &PointRecord) {
    eprintln!(
        "{:?} {} rate {:.0} rep {}: sustainable={} p99={:?} ms queue={:.4} slope_upper={:?}",
        record.phase,
        record.strategy,
        record.offered_rate,
        record.repetition,
        record.sustainable,
        record.latency_p99_ms,
        record.final_queue_fraction,
        record.queue_slope_upper_95,
    );
}

fn execute() -> Result<bool, Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(config_path), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    let config_path = PathBuf::from(config_path);
    let output = PathBuf::from(output);
    let config = SaturationConfig::load(&config_path)?;
    let scenario = config.load_scenario(&config_path)?;
    let scenario_name = config
        .scenario
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("scenario path has no file name")?
        .to_string();
    let environment = Environment::capture();
    if environment.build_profile != "release" {
        eprintln!("warning: debug build; results are not performance measurements");
    }
    let watchdog = Watchdog::start(
        (config.limits.max_rss_gib * (1u64 << 30) as f64) as u64,
        Duration::from_millis(config.limits.rss_sample_interval_ms),
    );

    let calibrated_rate = calibrate(&Stream::generate(&scenario, config.calibration_payments));
    let longest = (config.screening.warmup_seconds + config.screening.measure_seconds)
        .max(config.confirmed.warmup_seconds + config.confirmed.measure_seconds);
    let length = (calibrated_rate * config.headroom * longest)
        .ceil()
        .min(MAX_STREAM_LENGTH);
    eprintln!("calibrated {calibrated_rate:.0} payments/s; generating {length:.0} payments");
    let stream = Stream::generate(&scenario, length as u64);
    if watchdog.over_limit() {
        return Err("memory limit exceeded while generating the stream".into());
    }

    let search = Search {
        config: &config,
        scenario_name: &scenario_name,
        stream: &stream,
        calibrated_rate,
        environment: &environment,
        watchdog: &watchdog,
    };
    let mut strategies = config.strategies(&stream);
    if strategies.is_empty() {
        return Err("the configuration selects no strategy".into());
    }
    let mut records = Vec::new();
    let mut samples = Vec::new();
    let mut knees = Vec::new();
    for strategy in strategies.iter_mut() {
        match search.screen(strategy.as_mut(), &mut records, log) {
            Some(knee) => knees.push(knee),
            None => eprintln!("{}: no sustainable screening rate", strategy.name()),
        }
        write_records(&output, "points", &records)?;
    }
    let mut completed = knees.len() == strategies.len();
    if completed {
        let rates = confirmed_rates(&knees, &config.confirm_fractions, search.max_rate());
        eprintln!("screening knees {knees:?}; confirming rates {rates:?}");
        completed = search.confirm(&mut strategies, &rates, &mut records, &mut samples, log);
    }
    write_records(&output, "points", &records)?;
    write_records(&output, "queue", &samples)?;
    std::fs::copy(&config_path, output.join("saturation.toml"))?;
    eprintln!("wrote {} points to {}", records.len(), output.display());
    Ok(completed && records.iter().all(|record| record.pass_correctness))
}
