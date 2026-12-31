//! What the agent's computer remembers, so that no order works twice: not after a restart, not
//! with a clock that goes back, and not when a server held it back.

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use support::*;
use yapp_agent_orders::*;

/// The example order, issued so many seconds later and with a number of its own.
fn later(seconds: u64, number: u8) -> OrderDraft {
    OrderDraft {
        issued: time(ISSUED + seconds),
        expires: time(ISSUED + seconds + 600),
        number: Number::from_random([number; 16]),
        ..draft()
    }
}

/// What a computer whose clock shows `now` says to `draft`.
fn at(now: u64, draft: &OrderDraft, memory: &mut Disk) -> Result<Follows, Refusal> {
    let desk = Desk {
        now,
        ..Desk::default()
    };
    let order = draft.sign(&day_key()).unwrap();
    desk.take(&order, memory).map(|taken| taken.follows())
}

#[test]
fn an_order_works_once() {
    let mut memory = Disk::default();
    let order = draft();
    assert_eq!(at(ISSUED + 5, &order, &mut memory), Ok(Follows::First));
    let again = at(ISSUED + 5, &order, &mut memory);
    assert_eq!(again, Err(Refusal::UsedBefore));
}

#[test]
fn a_used_order_stays_used_when_the_clock_goes_back() {
    let mut memory = Disk::default();
    assert!(at(ISSUED + 5, &draft(), &mut memory).is_ok());
    // It ends, a day goes by, and the clock is set back to when it was good.
    let day_after = ISSUED + 86_400;
    note_the_time(&mut memory, time(day_after)).unwrap();
    assert_eq!(
        at(ISSUED + 6, &draft(), &mut memory),
        Err(Refusal::ClockWentBack {
            now: time(ISSUED + 6),
            latest: time(day_after),
        })
    );
    // Even when the owner says at the computer that the clock is right now.
    let clear = |kept: &mut Kept| kept.set_clock_right(time(ISSUED + 6));
    memory.change(clear).unwrap();
    assert_eq!(
        at(ISSUED + 6, &draft(), &mut memory),
        Err(Refusal::UsedBefore)
    );
}

#[test]
fn after_a_jump_ahead_the_owner_can_set_the_clock_right() {
    let mut memory = Disk::default();
    note_the_time(&mut memory, time(ISSUED + 9_000_000)).unwrap();
    assert!(at(ISSUED + 5, &draft(), &mut memory).is_err());
    let clear = |kept: &mut Kept| kept.set_clock_right(time(ISSUED + 5));
    memory.change(clear).unwrap();
    assert_eq!(at(ISSUED + 5, &draft(), &mut memory), Ok(Follows::First));
}

#[test]
fn an_order_held_back_doesnt_come_alive_when_the_clock_goes_back() {
    let mut memory = Disk::default();
    // It was never delivered, so only the noted time tells that it's over.
    note_the_time(&mut memory, time(ISSUED + 3600)).unwrap();
    assert_eq!(
        at(ISSUED + 5, &draft(), &mut memory),
        Err(Refusal::ClockWentBack {
            now: time(ISSUED + 5),
            latest: time(ISSUED + 3600),
        })
    );
    assert_eq!(
        note_the_time(&mut memory, time(ISSUED + 5)),
        Err(Refusal::ClockWentBack {
            now: time(ISSUED + 5),
            latest: time(ISSUED + 3600),
        })
    );
}

#[test]
fn a_clock_set_back_by_a_little_makes_nothing_younger() {
    let mut memory = Disk::default();
    note_the_time(&mut memory, time(ISSUED + 600)).unwrap();
    // By this clock it would still be good for a minute.
    let refused = at(ISSUED + 540, &draft(), &mut memory);
    assert_eq!(refused, Err(Refusal::TooOld));
    let new = later(500, 1);
    assert_eq!(at(ISSUED + 540, &new, &mut memory), Ok(Follows::First));
    let refused = at(ISSUED + 539, &later(501, 2), &mut memory);
    assert!(matches!(refused, Err(Refusal::ClockWentBack { .. })));
}

#[test]
fn a_refused_order_moves_the_clock_on_too() {
    let mut memory = Disk::default();
    let refused = at(ISSUED + 700, &draft(), &mut memory);
    assert_eq!(refused, Err(Refusal::TooOld));
    let refused = at(ISSUED + 5, &draft(), &mut memory);
    assert!(matches!(refused, Err(Refusal::ClockWentBack { .. })));
}

#[test]
fn something_that_isnt_the_owners_doesnt_touch_the_memory() {
    let mut memory = Disk::default();
    let before = memory.first.clone();
    let stranger = DayKey::from_random(&[7; 32]).unwrap();
    let by_a_stranger = draft().sign(&stranger).unwrap();
    // It names the owner's day key, with a signature of another.
    let forged = signed_anyway(without_signature(&example("order")), "agent_secret");
    let forged = SignedOrder::from_bytes(&forged).unwrap();
    for order in [by_a_stranger, forged] {
        assert!(Desk::default().take(&order, &mut memory).is_err());
        assert_eq!(memory.first, before);
    }
}

#[test]
fn after_a_newer_order_no_older_one_is_taken() {
    let mut memory = Disk::default();
    let now = ISSUED + 100;
    assert!(at(now, &later(50, 1), &mut memory).is_ok());
    for number in [1, 2] {
        assert_eq!(
            at(now, &later(49, number), &mut memory),
            Err(Refusal::NewerTaken {
                issued: time(ISSUED + 49),
                newest: time(ISSUED + 50),
            })
        );
    }
}

#[test]
fn two_orders_of_the_same_second_each_work_once() {
    let mut memory = Disk::default();
    let now = ISSUED + 5;
    for number in [1, 2] {
        assert!(at(now, &later(0, number), &mut memory).is_ok());
    }
    for number in [1, 2] {
        let again = at(now, &later(0, number), &mut memory);
        assert_eq!(again, Err(Refusal::UsedBefore));
    }
}

/// A second trusted device, with its own chip and day key.
fn second_device() -> (DevicePublicKey, DayKey, SignedDayCert) {
    let chip = SigningKey::from_slice(&[5; 32]).unwrap();
    let public = chip.verifying_key().to_sec1_point(false);
    let public = DevicePublicKey::from_x963(public.as_bytes()).unwrap();
    let day_key = DayKey::from_random(&[6; 32]).unwrap();
    let to_sign = DayCertDraft {
        day_key: day_key.public(),
        device: public.fingerprint(),
        ..certificate_draft()
    }
    .to_sign()
    .unwrap();
    let signature: Signature = chip.sign(to_sign.bytes());
    let signature = DeviceSignature::from_raw(signature.to_bytes().as_slice()).unwrap();
    let certificate = to_sign.signed(&signature, &public).unwrap();
    (public, day_key, certificate)
}

#[test]
fn a_second_device_with_a_slower_clock_is_refused_and_told_why() {
    let (public, day_key_2, certificate) = second_device();
    let devices = vec![device(), public];
    let mut memory = Disk::default();
    let first = Desk {
        devices: devices.clone(),
        now: ISSUED + 65,
        ..Desk::default()
    };
    let order = later(60, 1).sign(&day_key()).unwrap();
    assert!(first.take(&order, &mut memory).is_ok());

    // Written after it, by a clock that's half a minute behind.
    let second = Desk {
        devices,
        now: ISSUED + 70,
        certificate,
        ..Desk::default()
    };
    let order = later(35, 2).sign(&day_key_2).unwrap();
    let refusal = second.take(&order, &mut memory).unwrap_err();
    assert_eq!(
        refusal,
        Refusal::NewerTaken {
            issued: time(ISSUED + 35),
            newest: time(ISSUED + 60),
        }
    );
    assert_eq!(
        refusal.to_string(),
        "a newer order was already taken. If this one is newer, the clock of the device it was \
         signed on is behind the other device's"
    );

    // A few seconds on, its orders count, and it has a row of its own.
    let order = later(61, 3).sign(&day_key_2).unwrap();
    let taken = second.take(&order, &mut memory).unwrap();
    assert_eq!(taken.follows(), Follows::First);
}

#[test]
fn an_order_that_cant_be_saved_isnt_given_out() {
    let mut memory = Disk {
        full: true,
        ..Disk::default()
    };
    let refused = at(ISSUED + 5, &draft(), &mut memory);
    assert_eq!(refused, Err(Refusal::MemoryUnavailable));
    let noted = note_the_time(&mut memory, time(ISSUED));
    assert_eq!(noted, Err(Refusal::MemoryUnavailable));
}

#[test]
fn a_memory_that_is_gone_or_broken_is_no_new_start() {
    let whole = Disk::default().first;
    let broken = whole.clone().map(|mut bytes| {
        bytes.pop();
        bytes
    });
    for (first, second) in [
        (None, None),
        (whole.clone(), None),
        (None, whole.clone()),
        (broken.clone(), broken.clone()),
        (whole, broken),
        (Some(vec![]), Some(vec![])),
    ] {
        let mut memory = Disk {
            first,
            second,
            full: false,
        };
        let refused = at(ISSUED + 5, &draft(), &mut memory);
        assert_eq!(refused, Err(Refusal::MemoryUnavailable));
    }
}

#[test]
fn a_place_brought_back_from_a_backup_is_noticed() {
    let mut memory = Disk::default();
    let backup = memory.first.clone();
    assert!(at(ISSUED + 5, &draft(), &mut memory).is_ok());
    memory.first = backup;
    let refused = at(ISSUED + 6, &draft(), &mut memory);
    assert_eq!(refused, Err(Refusal::MemoryPlacesDiffer));
}

#[test]
fn an_order_tells_whether_the_one_before_it_was_taken() {
    let mut memory = Disk::default();
    let now = ISSUED + 100;
    let after = |seconds, number, previous: Option<u8>| OrderDraft {
        previous: previous.map(|number| Number::from_random([number; 16])),
        ..later(seconds, number)
    };
    let mut take = |order: OrderDraft| at(now, &order, &mut memory).unwrap();
    assert_eq!(take(after(1, 1, None)), Follows::First);
    assert_eq!(take(after(2, 2, Some(1))), Follows::TheLastTaken);
    // Number 3 was never delivered. The work goes on, and the owner is told.
    let missing = Follows::AMissingOne(Number::from_random([3; 16]));
    assert_eq!(take(after(4, 4, Some(3))), missing);
    assert_eq!(take(after(5, 5, Some(4))), Follows::TheLastTaken);
    // The app was installed anew.
    assert_eq!(take(after(6, 6, None)), Follows::StartsAgain);
}

#[test]
fn a_first_order_that_names_another_before_it_misses_one() {
    let order = OrderDraft {
        previous: Some(Number::from_random([9; 16])),
        ..draft()
    };
    let missing = Follows::AMissingOne(Number::from_random([9; 16]));
    assert_eq!(at(ISSUED + 5, &order, &mut Disk::default()), Ok(missing));
}
