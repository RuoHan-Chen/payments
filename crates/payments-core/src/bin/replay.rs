use payments_core::strategy;
use payments_core::{replay, run, Scenario};
use std::error::Error;
use std::process::ExitCode;

const USAGE: &str = "usage: replay <scenario.toml> [--batch-size N]";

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
    let path = args.next().ok_or(USAGE)?;
    let batch_size = match (args.next().as_deref(), args.next(), args.next()) {
        (None, _, _) => 100,
        (Some("--batch-size"), Some(value), None) => value.parse::<usize>()?,
        _ => return Err(USAGE.into()),
    };
    if batch_size == 0 {
        return Err("--batch-size must be positive".into());
    }

    let scenario = Scenario::load(path)?;
    let reference = run(&scenario);
    let mut matched = true;
    let mut reports = Vec::new();
    for mut strategy in strategy::all(&scenario) {
        match replay(strategy.as_mut(), &scenario, &reference, batch_size) {
            Ok(report) => reports.push(report),
            Err(divergence) => {
                eprintln!("{}: {divergence}", strategy.name());
                matched = false;
            }
        }
    }
    println!("{}", serde_json::to_string_pretty(&reports)?);
    Ok(matched)
}
