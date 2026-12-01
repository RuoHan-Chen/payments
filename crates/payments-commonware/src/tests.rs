use super::*;
use payments_core::strategy::hash_balances;
use payments_core::{run, TraceGenerator, Workload};

fn scenario(workload: Workload, payments: u64) -> Scenario {
    let mut scenario: Scenario =
        toml::from_str(include_str!("../../../scenarios/m0-uniform-10k.toml")).unwrap();
    scenario.workload = workload;
    scenario.payments = payments;
    scenario.accounts = 200;
    scenario
}

/// Replays the trace, closing every `batch_size` accepted payments, and checks every decision,
/// the balances after each close and the final hash against the reference ledger.
fn replay_matches(scenario: &Scenario, batch_size: usize) -> Counters {
    let reference = run(scenario);
    let payments: Vec<Payment> = TraceGenerator::new(scenario).collect();
    let decisions: Vec<Decision> = reference.manifest.iter().map(|e| e.decision).collect();
    let mut adapter = BajillionPartial::new(scenario, &payments, &decisions, batch_size);
    for round in 0..2 {
        for (payment, expected) in payments.iter().zip(&decisions) {
            assert_eq!(adapter.submit(payment), *expected, "round {round}");
            if adapter.pending() >= batch_size {
                let artifact = adapter.close().unwrap();
                assert!(artifact.entries() > 0 && artifact.encoded_len() > 0);
                adapter.apply(&artifact).unwrap();
                assert_eq!(adapter.settled_balances(), adapter.admitted_balances());
            }
        }
        if let Some(artifact) = adapter.close() {
            adapter.apply(&artifact).unwrap();
        }
        assert_eq!(
            hash_balances(adapter.settled_balances()),
            reference.final_hash
        );
        let counters = adapter.counters();
        assert_eq!(counters.faults, 0);
        assert_eq!(counters.states_acknowledged, reference.counts.accepted);
        if round == 0 {
            adapter.reset();
        } else {
            return counters;
        }
    }
    unreachable!()
}

#[test]
fn uniform_trace_matches_reference() {
    let counters = replay_matches(&scenario(Workload::Uniform, 2_000), 100);
    assert!(counters.closes_checked >= 19);
}

#[test]
fn repeated_pair_trace_matches_reference() {
    let mut scenario = scenario(Workload::RepeatedPairs { pairs: 20 }, 2_000);
    scenario.initial_balance = 10_000_000;
    replay_matches(&scenario, 100);
}

#[test]
fn hot_recipient_trace_matches_reference() {
    let workload = Workload::HotRecipient {
        recipients: 5,
        hot_share_ppm: 800_000,
    };
    replay_matches(&scenario(workload, 2_000), 100);
}

#[test]
fn single_payment_closes_match_reference() {
    replay_matches(&scenario(Workload::Uniform, 300), 1);
}

#[test]
fn close_is_rejected_by_the_validator_after_tampering_with_the_checkpoint() {
    let scenario = scenario(Workload::Uniform, 50);
    let reference = run(&scenario);
    let payments: Vec<Payment> = TraceGenerator::new(&scenario).collect();
    let decisions: Vec<Decision> = reference.manifest.iter().map(|e| e.decision).collect();
    let mut adapter = BajillionPartial::new(&scenario, &payments, &decisions, 1_000);
    for payment in &payments {
        adapter.submit(payment);
    }
    let artifact = adapter.close().unwrap();
    // A validator whose checkpoint is one epoch ahead must refuse the close.
    adapter.checkpoint.summary.epoch += 1;
    let before = adapter.settled_balances().to_vec();
    assert_eq!(adapter.apply(&artifact), Err(ApplyError::Malformed));
    assert_eq!(adapter.settled_balances(), before);
}

#[test]
fn a_request_for_another_epoch_is_refused() {
    let scenario = scenario(Workload::Uniform, 50);
    let reference = run(&scenario);
    let payments: Vec<Payment> = TraceGenerator::new(&scenario).collect();
    let decisions: Vec<Decision> = reference.manifest.iter().map(|e| e.decision).collect();
    let mut adapter = BajillionPartial::new(&scenario, &payments, &decisions, 1_000);
    adapter.epoch = 7;
    assert_eq!(
        adapter.submit(&payments[0]),
        Decision::Rejected(Reason::InvalidSignature)
    );
}
