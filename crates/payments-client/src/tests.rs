use super::*;
use payments_commonware::approval::{admit_and_countersign, verify_request};

fn scenario() -> Scenario {
    let mut scenario = Scenario::new(7, 3);
    scenario.accounts = 2;
    scenario.initial_balance = 100;
    scenario
}

fn payment(id: u64, payer: u32, payee: u32, amount: u64, seq: u64) -> Payment {
    Payment {
        id,
        payer,
        payee,
        amount,
        seq,
        signature: [0; 64],
    }
}

#[test]
fn prepared_request_can_be_verified_before_recording() {
    let namespace = Namespace::new(NAMESPACE_BYTES);
    let mut client = Client::new(&scenario(), namespace.clone());
    let prepared = client.prepare(&payment(1, 0, 1, 5, 0)).unwrap();
    let request = prepared.signed_request().clone();
    assert!(verify_request(&request, &namespace, client.epoch()).is_some());
    assert_eq!(client.record(prepared, true), request);
}

#[test]
fn request_extends_last_acknowledged_state_not_after_reject() {
    let scenario = scenario();
    let namespace = Namespace::new(NAMESPACE_BYTES);
    let operator = PrivateKey::from_seed(OPERATOR_SEED);
    let mut client = Client::new(&scenario, namespace.clone());
    let accounts = client.accounts().to_vec();
    let empty_root = Map::empty().root::<Sha256>();

    let first = client.record(client.prepare(&payment(1, 0, 1, 5, 0)).unwrap(), true);
    let first_verified = verify_request(&first, &namespace, client.epoch()).unwrap();
    let first_approved =
        admit_and_countersign(first_verified, None, &empty_root, &operator, &namespace).unwrap();

    let rejected = client.prepare(&payment(2, 0, 1, 3, 1)).unwrap();
    client.record(rejected, false);

    let third = client.record(client.prepare(&payment(3, 0, 1, 2, 1)).unwrap(), true);
    let third_verified = verify_request(&third, &namespace, client.epoch()).unwrap();
    let third_approved = admit_and_countersign(
        third_verified,
        Some((&first_approved.state, &first_approved.payments)),
        &empty_root,
        &operator,
        &namespace,
    )
    .unwrap();

    assert_eq!(
        third_approved.payments,
        Map::new([(accounts[1].clone(), 7)]).unwrap()
    );
}

#[test]
fn epoch_rollover_fresh_map_previous_root_carried() {
    let scenario = scenario();
    let namespace = Namespace::new(NAMESPACE_BYTES);
    let operator = PrivateKey::from_seed(OPERATOR_SEED);
    let mut client = Client::new(&scenario, namespace.clone());
    let accounts = client.accounts().to_vec();
    let empty_root = Map::empty().root::<Sha256>();

    let first = client.record(client.prepare(&payment(1, 0, 1, 5, 0)).unwrap(), true);
    let first_verified = verify_request(&first, &namespace, client.epoch()).unwrap();
    let first_approved =
        admit_and_countersign(first_verified, None, &empty_root, &operator, &namespace).unwrap();
    let previous_root = first_approved.state.payments;

    client.roll_epoch();
    let second = client.record(client.prepare(&payment(2, 0, 1, 2, 1)).unwrap(), true);
    assert_eq!(client.epoch(), FIRST_EPOCH + 1);
    assert_eq!(second.previous, previous_root);
    assert_eq!(second.batch, Map::new([(accounts[1].clone(), 2)]).unwrap());
    assert_eq!(second.latest, empty_root);

    let second_verified = verify_request(&second, &namespace, client.epoch()).unwrap();
    let second_approved =
        admit_and_countersign(second_verified, None, &previous_root, &operator, &namespace)
            .unwrap();
    assert_eq!(
        second_approved.payments,
        Map::new([(accounts[1].clone(), 2)]).unwrap()
    );
}
