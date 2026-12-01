use crate::ledger::{Decision, Reason};
use crate::manifest::run;
use crate::replay::{replay, Divergence};
use crate::scenario::{Scenario, Workload};
use crate::strategy::{
    self, hash_balances, ApplyError, Artifact, Individual, NetClearing, OrderedBatch, Strategy,
};
use crate::trace::{derive_signing_keys, sign_payment, Payment};
use crate::TraceGenerator;
use proptest::prelude::*;

fn scenario(seed: u64, accounts: u32, payments: u64, workload: Workload) -> Scenario {
    let mut scenario = Scenario::new(seed, payments);
    scenario.accounts = accounts;
    scenario.workload = workload;
    scenario.checkpoint_interval = 100;
    scenario.validate().unwrap();
    scenario
}

fn signed(scenario: &Scenario, id: u64, payer: u32, payee: u32, amount: u64, seq: u64) -> Payment {
    let keys = derive_signing_keys(scenario);
    sign_payment(id, payer, payee, amount, seq, &keys[payer as usize])
}

#[test]
fn every_strategy_reproduces_the_reference_at_all_sizes_and_workloads() {
    for payments in [100, 1_000, 10_000] {
        for workload in [
            Workload::Uniform,
            Workload::RepeatedPairs { pairs: 100 },
            Workload::HotRecipient {
                recipients: 3,
                hot_share_ppm: 800_000,
            },
        ] {
            let scenario = scenario(17, 128, payments, workload);
            let reference = run(&scenario);
            for batch_size in [1, 7, 100, 1_000] {
                for mut strategy in strategy::all(&scenario) {
                    let report = replay(strategy.as_mut(), &scenario, &reference, batch_size)
                        .unwrap_or_else(|divergence| {
                            panic!("{} diverged: {divergence}", strategy.name())
                        });
                    assert_eq!(report.counts, reference.counts);
                    assert_eq!(report.final_hash, hex::encode(reference.final_hash));
                    assert_eq!(
                        report.admitted_checkpoints_matched,
                        reference.checkpoints.len()
                    );
                    assert_eq!(strategy.pending(), 0);
                }
            }
        }
    }
}

#[test]
fn default_10k_scenario_matches_for_every_strategy() {
    let scenario = Scenario::new(1, 10_000);
    let reference = run(&scenario);
    for mut strategy in strategy::all(&scenario) {
        let report = replay(strategy.as_mut(), &scenario, &reference, 100).unwrap();
        // Rejected payments shift close boundaries off the checkpoint grid, so only the
        // settle-on-submit strategy is guaranteed to match settled state at every checkpoint.
        if strategy.name() == "individual" {
            assert_eq!(
                report.settled_checkpoints_matched,
                reference.checkpoints.len()
            );
        }
    }
}

#[test]
fn closes_happen_at_exactly_the_configured_accepted_count() {
    let mut scenario = scenario(3, 16, 1_000, Workload::Uniform);
    scenario.rejection_ppm = 0;
    let reference = run(&scenario);
    assert_eq!(reference.counts.accepted, 1_000);

    let mut batch = OrderedBatch::new(&scenario);
    let report = replay(&mut batch, &scenario, &reference, 300).unwrap();
    assert_eq!(report.closes, 4);
    assert_eq!(report.final_batch_size, 100);
    assert_eq!(report.artifact_entries, 1_000);
    assert_eq!(report.artifact_bytes, 96_000);
    // With no rejections, the checkpoints at 300, 600 and 900 land on close boundaries.
    assert_eq!(report.settled_checkpoints_matched, 3);

    let mut net = NetClearing::new(&scenario);
    let report = replay(&mut net, &scenario, &reference, 300).unwrap();
    assert_eq!(report.closes, 4);
    // At most one row per account per close, so netting carries fewer entries than payments.
    assert!(report.artifact_entries <= 4 * 16);

    let mut individual = Individual::new(&scenario);
    let report = replay(&mut individual, &scenario, &reference, 300).unwrap();
    assert_eq!(report.closes, 0);
    assert_eq!(
        report.settled_checkpoints_matched,
        reference.checkpoints.len()
    );
}

#[test]
fn settled_balances_change_only_on_apply() {
    let scenario = scenario(4, 3, 0, Workload::Uniform);
    let initial = vec![scenario.initial_balance; 3];
    let payment = signed(&scenario, 0, 0, 1, 25, 0);

    let mut individual = Individual::new(&scenario);
    assert_eq!(individual.submit(&payment), Decision::Accepted);
    assert_eq!(individual.settled_balances(), &[9_975, 10_025, 10_000]);
    assert!(individual.close().is_none());

    let mut deferred: Vec<Box<dyn Strategy>> = vec![
        Box::new(OrderedBatch::new(&scenario)),
        Box::new(NetClearing::new(&scenario)),
    ];
    for strategy in &mut deferred {
        assert_eq!(strategy.submit(&payment), Decision::Accepted);
        assert_eq!(strategy.pending(), 1);
        assert_eq!(strategy.admitted_balances(), &[9_975, 10_025, 10_000]);
        assert_eq!(strategy.settled_balances(), initial.as_slice());
        let artifact = strategy.close().unwrap();
        assert_eq!(strategy.settled_balances(), initial.as_slice());
        strategy.apply(&artifact).unwrap();
        assert_eq!(strategy.settled_balances(), &[9_975, 10_025, 10_000]);
        assert!(strategy.close().is_none());
    }
}

#[test]
fn unsettled_credits_are_spendable_and_net_out() {
    let mut scenario = scenario(5, 3, 0, Workload::Uniform);
    scenario.initial_balance = 1;
    let first = signed(&scenario, 0, 0, 1, 1, 0);
    let second = signed(&scenario, 1, 1, 2, 2, 0);

    let mut net = NetClearing::new(&scenario);
    assert_eq!(net.submit(&first), Decision::Accepted);
    assert_eq!(net.submit(&second), Decision::Accepted);
    let artifact = net.close().unwrap();
    // Account 1 received 1 and paid 2, so its net row is -1.
    assert_eq!(
        artifact,
        Artifact::NetDeltas(vec![(0, -1), (1, -1), (2, 2)])
    );
    net.apply(&artifact).unwrap();
    assert_eq!(net.settled_balances(), &[0, 0, 3]);

    let mut batch = OrderedBatch::new(&scenario);
    assert_eq!(batch.submit(&first), Decision::Accepted);
    assert_eq!(batch.submit(&second), Decision::Accepted);
    let artifact = batch.close().unwrap();
    assert_eq!(artifact, Artifact::Payments(vec![first, second]));
    batch.apply(&artifact).unwrap();
    assert_eq!(batch.settled_balances(), &[0, 0, 3]);
}

#[test]
fn offsetting_payments_net_to_an_empty_row_set() {
    let scenario = scenario(6, 2, 0, Workload::Uniform);
    let mut net = NetClearing::new(&scenario);
    assert_eq!(
        net.submit(&signed(&scenario, 0, 0, 1, 5, 0)),
        Decision::Accepted
    );
    assert_eq!(
        net.submit(&signed(&scenario, 1, 1, 0, 5, 0)),
        Decision::Accepted
    );
    let artifact = net.close().unwrap();
    assert_eq!(artifact, Artifact::NetDeltas(Vec::new()));
    net.apply(&artifact).unwrap();
    assert_eq!(net.settled_balances(), &[10_000, 10_000]);
}

#[test]
fn a_failing_artifact_leaves_settled_balances_untouched() {
    let scenario = scenario(7, 3, 0, Workload::Uniform);
    let initial = vec![scenario.initial_balance; 3];

    let mut batch = OrderedBatch::new(&scenario);
    let overdraft = Artifact::Payments(vec![
        signed(&scenario, 0, 0, 1, 10, 0),
        signed(&scenario, 1, 2, 1, 10_001, 0),
    ]);
    assert_eq!(batch.apply(&overdraft), Err(ApplyError::Overdraft(2)));
    assert_eq!(batch.settled_balances(), initial.as_slice());
    assert_eq!(
        batch.apply(&Artifact::NetDeltas(Vec::new())),
        Err(ApplyError::WrongArtifact)
    );

    let mut net = NetClearing::new(&scenario);
    for (artifact, error) in [
        (vec![(0, 10_001), (1, -10_001)], ApplyError::Overdraft(1)),
        (vec![(0, 5), (1, -4)], ApplyError::Malformed),
        (vec![(1, 5), (0, -5)], ApplyError::Malformed),
        (vec![(0, 5), (0, -5)], ApplyError::Malformed),
        (vec![(0, 5), (9, -5)], ApplyError::UnknownAccount(9)),
    ] {
        assert_eq!(net.apply(&Artifact::NetDeltas(artifact)), Err(error));
        assert_eq!(net.settled_balances(), initial.as_slice());
    }
    assert_eq!(
        net.apply(&Artifact::Payments(Vec::new())),
        Err(ApplyError::WrongArtifact)
    );
}

#[test]
fn resubmitting_a_settled_trace_settles_nothing_twice() {
    let scenario = scenario(8, 32, 500, Workload::Uniform);
    let reference = run(&scenario);
    for mut strategy in strategy::all(&scenario) {
        replay(strategy.as_mut(), &scenario, &reference, 50).unwrap();
        let settled = hash_balances(strategy.settled_balances());
        for payment in TraceGenerator::new(&scenario) {
            assert_eq!(
                strategy.submit(&payment),
                Decision::Rejected(Reason::Duplicate)
            );
        }
        assert_eq!(strategy.pending(), 0);
        assert!(strategy.close().is_none());
        assert_eq!(hash_balances(strategy.settled_balances()), settled);
    }
}

#[test]
fn reset_restores_the_initial_state() {
    let scenario = scenario(9, 32, 500, Workload::RepeatedPairs { pairs: 10 });
    let reference = run(&scenario);
    let initial = vec![scenario.initial_balance; 32];
    for mut strategy in strategy::all(&scenario) {
        let first = replay(strategy.as_mut(), &scenario, &reference, 64).unwrap();
        // Leave unsettled work behind so reset has something to discard.
        strategy.reset();
        let mut trace = TraceGenerator::new(&scenario);
        strategy.submit(&trace.next().unwrap());
        strategy.reset();
        assert_eq!(strategy.pending(), 0);
        assert_eq!(strategy.admitted_balances(), initial.as_slice());
        assert_eq!(strategy.settled_balances(), initial.as_slice());
        let second = replay(strategy.as_mut(), &scenario, &reference, 64).unwrap();
        assert_eq!(first, second);
    }
}

#[test]
fn replay_reports_a_divergence_from_a_different_reference() {
    let scenario = scenario(10, 32, 500, Workload::Uniform);
    let mut other = scenario.clone();
    other.seed += 1;
    let wrong_reference = run(&other);
    for mut strategy in strategy::all(&scenario) {
        let result = replay(strategy.as_mut(), &scenario, &wrong_reference, 50);
        assert!(
            result.is_err(),
            "{} accepted a wrong reference",
            strategy.name()
        );
    }

    let mut shorter = scenario.clone();
    shorter.payments = 400;
    let short_reference = run(&shorter);
    let mut strategy = Individual::new(&scenario);
    assert_eq!(
        replay(&mut strategy, &scenario, &short_reference, 50),
        Err(Divergence::TraceLength {
            expected: 400,
            actual: 401
        })
    );
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 48,
        ..ProptestConfig::default()
    })]

    #[test]
    fn randomized_replays_match_the_reference(
        seed in any::<u64>(),
        accounts in 2_u32..=20,
        payments in 0_u64..=400,
        initial_balance in 0_u64..=1_000,
        amount_max in 1_u64..=20,
        repeated in any::<bool>(),
        rejection_ppm in 0_u32..=50_000,
        batch_size in 1_usize..=120,
        checkpoint_interval in 1_u64..=150,
    ) {
        let workload = if repeated {
            Workload::RepeatedPairs {
                pairs: 1 + (seed as u32 % (accounts * (accounts - 1))),
            }
        } else {
            Workload::Uniform
        };
        let mut scenario = scenario(seed, accounts, payments, workload);
        scenario.initial_balance = initial_balance;
        scenario.amount_max = amount_max;
        scenario.rejection_ppm = rejection_ppm;
        scenario.checkpoint_interval = checkpoint_interval;
        scenario.validate().unwrap();

        let reference = run(&scenario);
        for mut strategy in strategy::all(&scenario) {
            let report = replay(strategy.as_mut(), &scenario, &reference, batch_size);
            prop_assert!(report.is_ok(), "{}: {:?}", strategy.name(), report);
            let report = report.unwrap();
            prop_assert_eq!(report.admitted_checkpoints_matched, reference.checkpoints.len());
            prop_assert_eq!(report.final_hash, hex::encode(reference.final_hash));
        }
    }
}
