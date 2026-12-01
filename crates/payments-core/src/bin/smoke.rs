use payments_core::{run, Decision, ReferenceLedger, Scenario, TraceGenerator, TraceHeader};
use serde::Serialize;
use std::error::Error;
use std::process::ExitCode;

#[derive(Serialize)]
struct Invariants {
    conservation: bool,
    manifest_matches_replay: bool,
    replay_leaves_balances_unchanged: bool,
}

#[derive(Serialize)]
struct Summary {
    header: TraceHeader,
    trace_checksum: String,
    counts: payments_core::Counts,
    final_hash: String,
    realized_rejection_rate: f64,
    invariants: Invariants,
}

fn main() -> ExitCode {
    match execute() {
        Ok(success) => success,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn execute() -> Result<ExitCode, Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: smoke <scenario.toml>")?;
    if args.next().is_some() {
        return Err("usage: smoke <scenario.toml>".into());
    }
    let scenario = Scenario::load(path)?;
    let run = run(&scenario);

    let mut ledger = ReferenceLedger::new(&scenario);
    let mut manifest_matches_replay = run.manifest.len() == scenario.payments as usize;
    for (position, payment) in TraceGenerator::new(&scenario).enumerate() {
        let decision = ledger.apply(&payment);
        let Some(entry) = run.manifest.get(position) else {
            manifest_matches_replay = false;
            continue;
        };
        manifest_matches_replay &= entry.position == position as u64
            && entry.id == payment.id
            && entry.decision == decision
            && entry.payer_balance == ledger.balances()[payment.payer as usize]
            && entry.payee_balance == ledger.balances()[payment.payee as usize];
    }
    manifest_matches_replay &= ledger.state_hash() == run.final_hash;
    let initial_total = u128::from(scenario.initial_balance) * u128::from(scenario.accounts);
    let final_total: u128 = ledger
        .balances()
        .iter()
        .map(|balance| u128::from(*balance))
        .sum();
    let conservation = initial_total == final_total;
    let replay_hash = ledger.state_hash();
    let replay_leaves_balances_unchanged = TraceGenerator::new(&scenario).all(|payment| {
        ledger.apply(&payment) == Decision::Rejected(payments_core::Reason::Duplicate)
    }) && ledger.state_hash() == replay_hash;
    let invariants = Invariants {
        conservation,
        manifest_matches_replay,
        replay_leaves_balances_unchanged,
    };
    let realized_rejection_rate = if scenario.payments == 0 {
        0.0
    } else {
        run.counts.rejected() as f64 / scenario.payments as f64
    };
    let summary = Summary {
        header: run.header,
        trace_checksum: hex::encode(run.trace_checksum),
        counts: run.counts,
        final_hash: hex::encode(run.final_hash),
        realized_rejection_rate,
        invariants,
    };
    println!("{}", serde_json::to_string_pretty(&summary)?);

    let success = conservation && manifest_matches_replay && replay_leaves_balances_unchanged;
    Ok(if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
