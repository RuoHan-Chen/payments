use super::*;
use payments_core::strategy::hash_balances;
use payments_core::{replay, run, TraceGenerator, Workload};

fn scenario(workload: Workload, payments: u64) -> Scenario {
    let mut scenario: Scenario =
        toml::from_str(include_str!("../../../scenarios/m0-uniform-10k.toml")).unwrap();
    scenario.workload = workload;
    scenario.payments = payments;
    scenario.accounts = 200;
    scenario
}

fn model(scenario: &Scenario) -> (GatewayModel, payments_core::Run, Vec<Payment>) {
    let reference = run(scenario);
    let payments: Vec<Payment> = TraceGenerator::new(scenario).collect();
    let decisions: Vec<Decision> = reference.manifest.iter().map(|e| e.decision).collect();
    let model = GatewayModel::new(scenario, &payments, &decisions);
    (model, reference, payments)
}

fn replay_matches(scenario: &Scenario, batch_size: usize) {
    let (mut model, reference, _) = model(scenario);
    for _ in 0..2 {
        replay(&mut model, scenario, &reference, batch_size).unwrap();
        assert_eq!(
            hash_balances(model.settled_balances()),
            reference.final_hash
        );
        let counters = model.counters();
        assert_eq!(counters.authorizations_rechecked, reference.counts.accepted);
        assert!(counters.authorizations_checked >= reference.counts.accepted);
        assert!(counters.batches_attested > 0);
    }
}

#[test]
fn uniform_trace_matches_reference() {
    let scenario = scenario(Workload::Uniform, 2_000);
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
fn repeated_pair_trace_matches_reference() {
    let mut scenario = scenario(Workload::RepeatedPairs { pairs: 20 }, 2_000);
    scenario.initial_balance = 10_000_000;
    replay_matches(&scenario, 100);
}

#[test]
fn single_payment_batches_match_reference() {
    replay_matches(&scenario(Workload::Uniform, 300), 1);
}

#[test]
fn an_authorization_for_another_amount_is_rejected() {
    let scenario = scenario(Workload::Uniform, 50);
    let (mut model, reference, payments) = model(&scenario);
    let position = reference
        .manifest
        .iter()
        .position(|entry| entry.decision == Decision::Accepted)
        .unwrap();
    let mut altered = payments[position].clone();
    altered.amount += 1;
    assert_eq!(
        model.submit(&altered),
        Decision::Rejected(Reason::InvalidSignature)
    );
}

#[test]
fn settlement_fails_whole_when_a_held_authorization_does_not_check() {
    let scenario = scenario(Workload::Uniform, 50);
    let (mut model, _, payments) = model(&scenario);
    for payment in &payments {
        model.submit(payment);
    }
    let artifact = model.close().unwrap();
    model.held[0].amount += 1;
    let before = model.settled_balances().to_vec();
    assert_eq!(model.apply(&artifact), Err(ApplyError::Malformed));
    assert_eq!(model.settled_balances(), before);
}

#[test]
fn artifact_size_is_one_row_per_touched_account_plus_the_attestation() {
    let scenario = scenario(Workload::Uniform, 50);
    let (mut model, _, payments) = model(&scenario);
    for payment in &payments {
        model.submit(payment);
    }
    let artifact = model.close().unwrap();
    assert_eq!(
        artifact.encoded_len(),
        artifact.entries() * DELTA_LENGTH + ATTESTATION_LENGTH
    );
}
