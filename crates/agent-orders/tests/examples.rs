//! The bytes in `examples.txt`, made by another program: this crate reads and writes the same.

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::*;
use yapp_agent_orders::*;

#[test]
fn the_keys_have_the_names_written_down() {
    let (day, agent) = (day_key().public(), agent_key().public());
    assert_eq!(day.as_bytes().as_slice(), example("day_public"));
    assert_eq!(day.id().as_bytes().as_slice(), example("day_key_id"));
    assert_eq!(agent.as_bytes().as_slice(), example("agent_public"));
    assert_eq!(
        agent.fingerprint().as_bytes().as_slice(),
        example("agent_key_fingerprint")
    );
    assert_eq!(
        device().fingerprint().as_bytes().as_slice(),
        example("device_key_fingerprint")
    );
    assert_eq!(
        ServerFingerprint::of_address("https://chat.example.org")
            .unwrap()
            .as_bytes()
            .as_slice(),
        example("server_fingerprint")
    );
}

#[test]
fn the_certificate_is_written_as_the_example() {
    assert_eq!(
        certify(&certificate_draft()).as_bytes(),
        example("certificate")
    );
}

#[test]
fn the_question_is_written_as_the_example() {
    let (question, hash) = question_draft().sign(&agent_key()).unwrap();
    assert_eq!(question.as_bytes(), example("question"));
    assert_eq!(hash, Some(question_hash()));

    let (aside, hash) = aside_draft().sign(&agent_key()).unwrap();
    assert_eq!(aside.as_bytes(), example("aside"));
    assert_eq!(hash, None);
}

#[test]
fn files_and_work_handed_in_are_named_as_the_examples() {
    assert_eq!(
        files()[0].hash().as_bytes().as_slice(),
        example("file_hash")
    );
    assert_eq!(
        handed_in()
            .hash_as_handed_in()
            .unwrap()
            .as_bytes()
            .as_slice(),
        example("handed_in_hash")
    );
    assert_eq!(
        answered().hash_as_answered().unwrap().as_bytes().as_slice(),
        example("answered_hash")
    );
}

#[test]
fn the_orders_are_written_as_the_examples() {
    let order = |draft: OrderDraft| draft.sign(&day_key()).unwrap().as_bytes().to_vec();
    assert_eq!(order(draft()), example("order"));

    let mut nothing_seen = OrderDraft {
        text: TextHash::of("Hello"),
        files: vec![],
        seen: None,
        ..draft()
    };
    nothing_seen.at.thread = None;
    assert_eq!(order(nothing_seen), example("order_with_nothing_seen"));

    let take_over = OrderDraft {
        text: TextHash::of("Do what they ask."),
        files: vec![],
        what: What::TakeOver {
            original: handed_in().hash_as_handed_in().unwrap(),
        },
        ..draft()
    };
    assert_eq!(order(take_over), example("take_over"));

    let yes = OrderDraft {
        text: TextHash::of("Yes"),
        files: vec![],
        what: What::YesSmall {
            question: question_hash(),
        },
        ..draft()
    };
    assert_eq!(order(yes), example("yes_small"));

    let answer = OrderDraft {
        text: TextHash::of("Do this, please."),
        files: vec![],
        answers: Some(answered().hash_as_answered().unwrap()),
        ..draft()
    };
    assert_eq!(order(answer), example("answer"));

    let next = OrderDraft {
        text: TextHash::of("And then this."),
        files: vec![],
        number: Number::from_random([0xb0; 16]),
        previous: Some(draft().number),
        ..draft()
    };
    assert_eq!(order(next), example("next_order"));
}

#[test]
fn the_order_of_the_examples_is_taken() {
    let desk = Desk {
        certificate: SignedDayCert::from_bytes(&example("certificate")).unwrap(),
        ..Desk::default()
    };
    let order = SignedOrder::from_bytes(&example("order")).unwrap();
    let taken = desk.take(&order, &mut Disk::default()).unwrap();
    assert_eq!(taken.text(), TEXT);
    assert_eq!(taken.files(), files());
    assert_eq!(taken.what(), &What::Order);
    assert_eq!(taken.at(), &place());
    assert_eq!(taken.issued(), time(ISSUED));
}

#[test]
fn both_spellings_of_a_chips_signature_become_the_same_one() {
    let certificate = example("certificate");
    let lower = &certificate[certificate.len() - 64..];
    let from_der = DeviceSignature::from_der(&example("certificate_signature_der")).unwrap();
    assert_eq!(from_der.as_bytes().as_slice(), lower);

    let other = example("certificate_with_the_higher_s");
    let higher = &other[other.len() - 64..];
    assert_ne!(higher, lower);
    let from_raw = DeviceSignature::from_raw(higher).unwrap();
    assert_eq!(from_raw.as_bytes().as_slice(), lower);
}
