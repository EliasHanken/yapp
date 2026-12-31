//! What holds for every order and for any bytes.

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use proptest::prelude::*;
use support::*;
use yapp_agent_orders::*;

prop_compose! {
    fn any_order()(
        text in ".{0,200}",
        files in prop::collection::vec(("[a-z]{1,9}[.][a-z]{1,4}", ".{0,9}"), 0..=MAX_FILES),
        seen in prop::option::of(any::<[u8; 32]>()),
        issued in ISSUED..ISSUED + 40_000,
        lasts in 1..=MAX_ORDER_SECONDS,
        // All zeros is refused, so the first byte isn't.
        first in 1_u8..,
        rest in any::<[u8; 15]>(),
        steer in any::<bool>(),
        answers in any::<bool>(),
        previous in any::<bool>(),
    ) -> (String, Vec<File>, OrderDraft) {
        let files: Vec<File> = files.iter().map(|(name, has)| file(name, has)).collect();
        let mut number = [first; 16];
        number[1..].copy_from_slice(&rest);
        let draft = OrderDraft {
            at: place(),
            text: TextHash::of(&text),
            files: hashes(&files),
            seen: seen.map(SaidHash::from_bytes),
            answers: answers.then(|| answered().hash_as_answered().unwrap()),
            issued: time(issued),
            expires: time(issued + lasts),
            number: Number::from_random(number),
            previous: previous.then(|| Number::from_random([first; 16])),
            what: if steer { What::Steer } else { What::Order },
        };
        (text, files, draft)
    }
}

/// A computer that expects just this order.
fn desk_for(text: &str, files: &[File], draft: &OrderDraft) -> Desk {
    Desk {
        text: text.to_owned(),
        files: files.to_vec(),
        last_said: draft.seen.map_or(LastSaid::Nothing, LastSaid::Said),
        answers: draft.answers.map(|_| answered()),
        now: draft.issued.unix_seconds(),
        ..Desk::default()
    }
}

proptest! {
    // Each case signs and checks several times, in a build without optimisation.
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn an_order_that_travelled_is_taken_as_it_was_signed((text, files, draft) in any_order()) {
        let sent = draft.sign(&day_key()).unwrap();
        let came = SignedOrder::from_bytes(sent.as_bytes()).unwrap();
        prop_assert_eq!(came.as_bytes(), sent.as_bytes());
        let taken = desk_for(&text, &files, &draft).take(&came, &mut Disk::default()).unwrap();
        prop_assert_eq!(taken.text(), text);
        prop_assert_eq!(taken.files(), files);
        prop_assert_eq!(taken.what(), &draft.what);
    }

    #[test]
    fn an_order_changed_on_the_way_is_refused(
        (text, files, draft) in any_order(),
        at in any::<prop::sample::Index>(),
        change in 1_u8..,
    ) {
        let mut bytes = draft.sign(&day_key()).unwrap().as_bytes().to_vec();
        let at = at.index(bytes.len());
        bytes[at] ^= change;
        if let Ok(order) = SignedOrder::from_bytes(&bytes) {
            prop_assert!(desk_for(&text, &files, &draft).take(&order, &mut Disk::default()).is_err());
        }
    }

    #[test]
    fn any_bytes_are_read_or_refused_without_breaking(
        kind in prop::sample::select(vec!["order", "certificate", "question"]),
        keep in any::<prop::sample::Index>(),
        rest in prop::collection::vec(any::<u8>(), 0..400),
    ) {
        // A true beginning, so that more than the first lines are reached.
        let mut bytes = example(kind);
        bytes.truncate(keep.index(bytes.len()));
        bytes.extend(rest);
        let _ = SignedOrder::from_bytes(&bytes);
        let _ = SignedDayCert::from_bytes(&bytes);
        let _ = SignedSaid::from_bytes(&bytes);
        let _ = DeviceSignature::from_der(&bytes);
        let _ = DevicePublicKey::from_x963(&bytes);
    }

    #[test]
    fn hidden_characters_are_where_they_are_said_to_be(text in any::<String>()) {
        for hidden in hidden_characters(&text) {
            prop_assert!(text[hidden.at..].starts_with(hidden.character));
        }
    }
}
