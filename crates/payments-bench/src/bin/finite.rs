use payments_bench::config::BenchConfig;
use payments_bench::environment::Environment;
use payments_bench::finite::{run_scenario, ScenarioInput};
use payments_bench::output::write_records;
use payments_bench::watchdog::Watchdog;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "usage: finite <bench.toml> <output-directory>";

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

fn execute() -> Result<bool, Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(config_path), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    let config_path = PathBuf::from(config_path);
    let output = PathBuf::from(output);
    let config = BenchConfig::load(&config_path)?;
    let scenarios = config.load_scenarios(&config_path)?;
    let environment = Environment::capture();
    if environment.build_profile != "release" {
        eprintln!("warning: debug build; results are not performance measurements");
    }
    let max_rss_bytes = (config.limits.max_rss_gib * (1u64 << 30) as f64) as u64;
    let watchdog = Watchdog::start(
        max_rss_bytes,
        Duration::from_millis(config.limits.rss_sample_interval_ms),
    );

    let mut records = Vec::new();
    let mut all_valid = true;
    for (name, scenario) in scenarios {
        eprintln!("preparing {name} ({} payments)", scenario.payments);
        let input = ScenarioInput::prepare(name, scenario);
        if watchdog.over_limit() {
            eprintln!("stopping: resident memory exceeded the limit while preparing the trace");
            all_valid = false;
            break;
        }
        let scenario_records = run_scenario(&config, &input, &environment, &watchdog, |record| {
            eprintln!(
                "{} {} w{} rep {} {:?}: {:.3} s",
                record.scenario,
                record.strategy,
                record.workers,
                record.repetition,
                record.termination,
                record.total_seconds
            );
        });
        all_valid &= scenario_records.iter().all(|record| record.valid);
        records.extend(scenario_records);
        // Partial results survive a later stop.
        write_records(&output, "records", &records)?;
        if !all_valid {
            break;
        }
    }
    write_records(&output, "records", &records)?;
    std::fs::copy(&config_path, output.join("bench.toml"))?;
    eprintln!("wrote {} records to {}", records.len(), output.display());
    Ok(all_valid)
}
