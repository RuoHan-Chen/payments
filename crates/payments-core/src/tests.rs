use crate::generator::TraceGenerator;
use crate::ledger::{Decision, Reason, ReferenceLedger};
use crate::manifest::{pair_totals, run};
use crate::scenario::{Scenario, Workload};
use crate::trace::{derive_signing_keys, sign_payment, Payment};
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

fn trace_and_intended(scenario: &Scenario) -> (Vec<Payment>, Vec<Decision>) {
    let mut generator = TraceGenerator::new(scenario);
    let trace: Vec<_> = generator.by_ref().collect();
    let intended = generator.intended_outcomes().to_vec();
    (trace, intended)
}

fn total_balance(balances: &[u64]) -> u128 {
    balances.iter().map(|balance| u128::from(*balance)).sum()
}

#[test]
fn scenario_defaults_and_validation() {
    let scenario = Scenario::from_toml("seed = 9\npayments = 4\n").unwrap();
    assert_eq!(scenario.accounts, 10_000);
    assert_eq!(scenario.initial_balance, 10_000);
    assert_eq!(scenario.amount_min, 1);
    assert_eq!(scenario.amount_max, 100);
    assert_eq!(scenario.workload, Workload::Uniform);
    assert_eq!(scenario.rejection_ppm, 10_000);
    assert_eq!(scenario.checkpoint_interval, 1_000);

    let mut scenario = scenario;
    scenario.accounts = 1;
    assert!(scenario.validate().is_err());
    scenario.accounts = 2;
    scenario.accounts = 10_000_001;
    assert!(scenario.validate().is_err());
    scenario.accounts = 2;
    scenario.payments = 10_000_001;
    assert!(scenario.validate().is_err());
    scenario.payments = 1;
    scenario.amount_min = 0;
    assert!(scenario.validate().is_err());
    scenario.amount_min = 2;
    scenario.amount_max = 1;
    assert!(scenario.validate().is_err());
    scenario.amount_min = 1;
    scenario.amount_max = 100;
    scenario.rejection_ppm = 1_000_001;
    assert!(scenario.validate().is_err());
    scenario.rejection_ppm = 10_000;
    scenario.checkpoint_interval = 0;
    assert!(scenario.validate().is_err());
    scenario.checkpoint_interval = 1_000;
    scenario.workload = Workload::RepeatedPairs { pairs: 0 };
    assert!(scenario.validate().is_err());
    scenario.workload = Workload::RepeatedPairs { pairs: 3 };
    assert!(scenario.validate().is_err());
}

#[test]
fn duplicate_precedes_a_bad_sequence() {
    let scenario = scenario(5, 3, 0, Workload::Uniform);
    let mut ledger = ReferenceLedger::new(&scenario);
    let first = signed(&scenario, 0, 0, 1, 1, 0);
    assert_eq!(ledger.apply(&first), Decision::Accepted);

    let duplicate_with_bad_sequence = signed(&scenario, 0, 0, 1, 1, 99);
    assert_eq!(
        ledger.apply(&duplicate_with_bad_sequence),
        Decision::Rejected(Reason::Duplicate)
    );
}

#[test]
fn invalid_signature_is_rejected_and_its_id_is_seen() {
    let scenario = scenario(6, 3, 0, Workload::Uniform);
    let mut ledger = ReferenceLedger::new(&scenario);
    let mut tampered = signed(&scenario, 1, 0, 1, 1, 0);
    tampered.signature[0] ^= 1;
    assert_eq!(
        ledger.apply(&tampered),
        Decision::Rejected(Reason::InvalidSignature)
    );
    let corrected = signed(&scenario, 1, 0, 1, 1, 0);
    assert_eq!(
        ledger.apply(&corrected),
        Decision::Rejected(Reason::Duplicate)
    );
}

#[test]
fn out_of_order_is_rejected_without_advancing_sequence() {
    let scenario = scenario(7, 3, 0, Workload::Uniform);
    let mut ledger = ReferenceLedger::new(&scenario);
    let out_of_order = signed(&scenario, 0, 0, 1, 1, 1);
    assert_eq!(
        ledger.apply(&out_of_order),
        Decision::Rejected(Reason::OutOfOrder)
    );
    let correct_sequence = signed(&scenario, 1, 0, 1, 1, 0);
    assert_eq!(ledger.apply(&correct_sequence), Decision::Accepted);
}

#[test]
fn insufficient_funds_is_rejected_without_advancing_sequence() {
    let mut scenario = scenario(8, 3, 0, Workload::Uniform);
    scenario.initial_balance = 0;
    let mut ledger = ReferenceLedger::new(&scenario);
    let first = signed(&scenario, 0, 0, 1, 1, 0);
    assert_eq!(
        ledger.apply(&first),
        Decision::Rejected(Reason::InsufficientFunds)
    );
    let second = signed(&scenario, 1, 0, 1, 1, 0);
    assert_eq!(
        ledger.apply(&second),
        Decision::Rejected(Reason::InsufficientFunds)
    );
}

#[test]
fn self_payment_is_malformed() {
    let scenario = scenario(9, 3, 0, Workload::Uniform);
    let mut ledger = ReferenceLedger::new(&scenario);
    let payment = signed(&scenario, 0, 1, 1, 1, 0);
    assert_eq!(
        ledger.apply(&payment),
        Decision::Rejected(Reason::Malformed)
    );
}

#[test]
fn credits_are_spendable_in_trace_order() {
    let mut scenario = scenario(10, 3, 0, Workload::Uniform);
    scenario.initial_balance = 1;
    let mut ledger = ReferenceLedger::new(&scenario);
    let first = signed(&scenario, 0, 0, 1, 1, 0);
    let second = signed(&scenario, 1, 1, 2, 2, 0);
    assert_eq!(ledger.apply(&first), Decision::Accepted);
    assert_eq!(ledger.apply(&second), Decision::Accepted);
    assert_eq!(ledger.balances(), &[0, 0, 3]);
}

#[test]
fn checked_arithmetic_rejects_credit_overflow() {
    let mut scenario = scenario(11, 2, 0, Workload::Uniform);
    scenario.initial_balance = u64::MAX;
    let mut ledger = ReferenceLedger::new(&scenario);
    let before = ledger.state_hash();
    let payment = signed(&scenario, 0, 0, 1, 1, 0);
    assert_eq!(
        ledger.apply(&payment),
        Decision::Rejected(Reason::Malformed)
    );
    assert_eq!(ledger.state_hash(), before);
    assert_eq!(ledger.balances(), &[u64::MAX, u64::MAX]);
}

fn check_size_scenario(scenario: &Scenario) -> crate::manifest::Run {
    let (trace, intended) = trace_and_intended(scenario);
    let mut ledger = ReferenceLedger::new(scenario);
    let decisions: Vec<_> = trace.iter().map(|payment| ledger.apply(payment)).collect();
    assert_eq!(decisions, intended);
    assert_eq!(
        total_balance(ledger.balances()),
        u128::from(scenario.initial_balance) * u128::from(scenario.accounts)
    );

    let run = run(scenario);
    assert_eq!(run.manifest.len(), scenario.payments as usize);
    assert_eq!(run.counts.total(), scenario.payments);
    assert_eq!(run.final_hash, ledger.state_hash());
    assert_eq!(
        run.manifest
            .iter()
            .map(|entry| entry.decision)
            .collect::<Vec<_>>(),
        decisions
    );

    let pair_totals = pair_totals(trace.clone(), &run.manifest);
    assert_eq!(
        pair_totals.values().map(|(_, count)| count).sum::<u64>(),
        run.counts.accepted
    );

    let before_replay = ledger.state_hash();
    for payment in &trace {
        assert_eq!(ledger.apply(payment), Decision::Rejected(Reason::Duplicate));
    }
    assert_eq!(ledger.state_hash(), before_replay);
    run
}

#[test]
fn traces_are_correct_and_deterministic_at_all_sizes_and_workloads() {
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
            let first = check_size_scenario(&scenario);
            let second = run(&scenario);
            assert_eq!(first.trace_checksum, second.trace_checksum);
            assert_eq!(first.manifest, second.manifest);
            assert_eq!(first.final_hash, second.final_hash);
            assert_eq!(first.checkpoints, second.checkpoints);
            assert_eq!(
                first.checkpoints.last().map(|(_, hash)| hash),
                Some(&first.final_hash)
            );

            let mut different_seed = scenario.clone();
            different_seed.seed += 1;
            assert_ne!(first.trace_checksum, run(&different_seed).trace_checksum);
        }
    }
}

#[test]
fn default_10k_uniform_rejection_rate_is_within_tolerance() {
    let scenario = Scenario::new(1, 10_000);
    let run = run(&scenario);
    let rate = run.counts.rejected() as f64 / scenario.payments as f64;
    assert!((0.005..=0.015).contains(&rate), "realized rate was {rate}");
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 64,
        ..ProptestConfig::default()
    })]

    #[test]
    fn randomized_traces_preserve_invariants(
        seed in any::<u64>(),
        accounts in 2_u32..=20,
        payments in 0_u64..=500,
        initial_balance in 0_u64..=1_000,
        amount_max in 1_u64..=20,
        repeated in any::<bool>(),
        rejection_ppm in 0_u32..=50_000,
    ) {
        let pair_count = accounts * (accounts - 1);
        let workload = if repeated {
            Workload::RepeatedPairs {
                pairs: 1 + (seed as u32 % pair_count),
            }
        } else {
            Workload::Uniform
        };
        let mut scenario = scenario(seed, accounts, payments, workload);
        scenario.initial_balance = initial_balance;
        scenario.amount_max = amount_max;
        scenario.rejection_ppm = rejection_ppm;
        scenario.validate().unwrap();

        let (trace, intended) = trace_and_intended(&scenario);
        let mut ledger = ReferenceLedger::new(&scenario);
        let decisions: Vec<_> = trace.iter().map(|payment| ledger.apply(payment)).collect();
        prop_assert_eq!(&decisions, &intended);
        prop_assert_eq!(
            total_balance(ledger.balances()),
            u128::from(scenario.initial_balance) * u128::from(scenario.accounts)
        );

        let first = run(&scenario);
        let second = run(&scenario);
        prop_assert_eq!(first.trace_checksum, second.trace_checksum);
        prop_assert_eq!(first.manifest, second.manifest);
        prop_assert_eq!(first.final_hash, second.final_hash);
    }
}

#[test]
fn hot_recipient_sends_the_configured_share_to_the_hot_payees() {
    let workload = Workload::HotRecipient {
        recipients: 10,
        hot_share_ppm: 800_000,
    };
    let scenario = scenario(21, 1_000, 20_000, workload);
    let trace: Vec<Payment> = TraceGenerator::new(&scenario).collect();
    let hot = trace.iter().filter(|payment| payment.payee < 10).count();
    // 80% directly plus 1% of the uniform remainder, within sampling error.
    assert!(
        (15_800..=16_300).contains(&hot),
        "{hot} payments to hot payees"
    );
    assert!(trace.iter().all(|payment| payment.payer != payment.payee));

    let mut invalid = scenario.clone();
    invalid.workload = Workload::HotRecipient {
        recipients: 0,
        hot_share_ppm: 800_000,
    };
    assert!(invalid.validate().is_err());
}
