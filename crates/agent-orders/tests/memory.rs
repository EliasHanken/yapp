//! What the agent's computer remembers, so that no order works twice: not after a restart, not
//! with a clock that goes back, and not when a server held it back.

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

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

/// The same, as the one after `previous` from its device.
fn after(seconds: u64, number: u8, previous: Option<u8>) -> OrderDraft {
    OrderDraft {
        previous: previous.map(|number| Number::from_random([number; 16])),
        ..later(seconds, number)
    }
}

fn missing(number: u8) -> Follows {
    Follows::AMissingOne(Number::from_random([number; 16]))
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
    // It ends, hours go by, and the clock is set back to when it was good.
    let hours_after = ISSUED + 30_000;
    note_the_time(&mut memory, time(hours_after)).unwrap();
    assert_eq!(
        at(ISSUED + 6, &draft(), &mut memory),
        Err(Refusal::ClockWentBack {
            now: time(ISSUED + 6),
            latest: time(hours_after),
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
    note_the_time(&mut memory, time(ISSUED + 30_000)).unwrap();
    assert!(at(ISSUED + 5, &draft(), &mut memory).is_err());
    let clear = |kept: &mut Kept| kept.set_clock_right(time(ISSUED + 5));
    memory.change(clear).unwrap();
    // The one that got a no keeps it. A new one works.
    let refused = at(ISSUED + 5, &draft(), &mut memory);
    assert_eq!(refused, Err(Refusal::NotDoneBefore));
    assert!(at(ISSUED + 5, &later(1, 1), &mut memory).is_ok());
}

#[test]
fn an_order_taken_ahead_of_time_isnt_undone_by_setting_the_clock_right() {
    let mut memory = Disk::default();
    let ahead = 9_000;
    assert!(at(ISSUED + ahead, &later(ahead, 1), &mut memory).is_ok());
    let clear = |kept: &mut Kept| kept.set_clock_right(time(ISSUED + 5));
    memory.change(clear).unwrap();
    let refused = at(ISSUED + 5, &later(1, 2), &mut memory);
    assert!(matches!(refused, Err(Refusal::NewerTaken { .. })));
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
    assert!(at(now, &later(0, 1), &mut memory).is_ok());
    assert!(at(now, &after(0, 2, Some(1)), &mut memory).is_ok());
    for number in [1, 2] {
        let again = at(now, &later(0, number), &mut memory);
        assert_eq!(again, Err(Refusal::UsedBefore));
    }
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
            stops: false,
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
    let mut take = |order: OrderDraft| at(now, &order, &mut memory).unwrap();
    assert_eq!(take(after(1, 1, None)), Follows::First);
    assert_eq!(take(after(2, 2, Some(1))), Follows::TheLastTaken);
    // Number 3 was never delivered. The work goes on, and the owner is told.
    assert_eq!(take(after(4, 4, Some(3))), missing(3));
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

/// "Do it" and "no, don't" within one second, and the server swaps them.
#[test]
fn one_reported_as_missing_isnt_done_afterwards() {
    let mut memory = Disk::default();
    let now = ISSUED + 5;
    assert_eq!(at(now, &after(0, 2, Some(1)), &mut memory), Ok(missing(1)));
    let refused = at(now, &after(0, 1, None), &mut memory);
    assert_eq!(refused, Err(Refusal::NotDoneBefore));
    // The next one says nothing false.
    let next = at(now, &after(1, 3, Some(2)), &mut memory);
    assert_eq!(next, Ok(Follows::TheLastTaken));
}

/// The device's clock was set back between the two, so the missing one looks newer.
#[test]
fn one_reported_as_missing_isnt_done_afterwards_though_it_looks_newer() {
    let mut memory = Disk::default();
    let now = ISSUED + 45;
    assert_eq!(at(now, &after(10, 2, Some(1)), &mut memory), Ok(missing(1)));
    for _ in 0..2 {
        let refused = at(now, &after(40, 1, None), &mut memory);
        assert_eq!(refused, Err(Refusal::NotDoneBefore));
    }
}

#[test]
fn in_one_second_a_devices_orders_are_taken_only_one_after_the_other() {
    let now = ISSUED + 5;
    // 1, 2 and 3 were written in one second, and 2 is held back at first.
    let mut memory = Disk::default();
    assert!(at(now, &after(0, 1, None), &mut memory).is_ok());
    for refused in [after(0, 3, Some(2)), after(0, 4, None)] {
        let refused = at(now, &refused, &mut memory);
        assert_eq!(refused, Err(Refusal::OutOfOrder));
    }
    let second = at(now, &after(0, 2, Some(1)), &mut memory);
    assert_eq!(second, Ok(Follows::TheLastTaken));

    // 3 comes first: it tells only that 2 is missing, and 1 isn't done after it either.
    let mut memory = Disk::default();
    assert_eq!(at(now, &after(0, 3, Some(2)), &mut memory), Ok(missing(2)));
    let first = at(now, &after(0, 1, None), &mut memory);
    assert_eq!(first, Err(Refusal::OutOfOrder));
}

#[test]
fn two_devices_may_order_in_the_same_second() {
    let (public, day_key_2, certificate) = second_device();
    let mut memory = Disk::default();
    assert!(at(ISSUED + 5, &later(0, 1), &mut memory).is_ok());
    let second = Desk {
        devices: vec![device(), public],
        certificate,
        ..Desk::default()
    };
    let order = later(0, 2).sign(&day_key_2).unwrap();
    let taken = second.take(&order, &mut memory).unwrap();
    assert_eq!(taken.follows(), Follows::First);
}

#[test]
fn a_refused_order_isnt_done_later() {
    let mut memory = Disk::default();
    let order = draft().sign(&day_key()).unwrap();
    let saw_another = Desk {
        last_said: LastSaid::Nothing,
        ..Desk::default()
    };
    let refused = saw_another.take(&order, &mut memory);
    assert_eq!(refused.err(), Some(Refusal::SawSomethingElse));
    let again = Desk::default().take(&order, &mut memory);
    assert_eq!(again.err(), Some(Refusal::NotDoneBefore));
}

#[test]
fn an_order_for_another_key_leaves_no_number() {
    let mut memory = Disk::default();
    let other = AgentKey::from_random(&[3; 32]).unwrap();
    let mut elsewhere = draft();
    elsewhere.at.agent_key = other.public().fingerprint();
    let refused = at(ISSUED + 5, &elsewhere, &mut memory);
    assert_eq!(refused, Err(Refusal::AnotherAgentKey));
    assert_eq!(at(ISSUED + 5, &draft(), &mut memory), Ok(Follows::First));
}

/// An order whose number says how many came before it, and that misses one if `gap`.
fn numbered(index: u16, gap: bool) -> OrderDraft {
    let number = |index: u16, kind: u8| {
        let mut number = [kind; 16];
        number[..2].copy_from_slice(&index.to_be_bytes());
        Number::from_random(number)
    };
    OrderDraft {
        number: number(index, 1),
        previous: gap.then(|| number(index, 2)),
        ..later(u64::from(index), 0)
    }
}

/// An agent's computer at `now` that gets an order of this day.
fn desk_of(certificate: &SignedDayCert, now: u64) -> Desk {
    Desk {
        now,
        certificate: certificate.clone(),
        ..Desk::default()
    }
}

#[test]
fn when_no_more_can_be_remembered_nothing_is_taken() {
    let mut memory = Disk::default();
    let many = u16::try_from(MAX_NOT_DONE).unwrap();
    let each = u16::try_from(MAX_NOT_DONE_PER_KEY).unwrap();
    // It takes many keys, each let in by the owner's device.
    let days: Vec<_> = (0..=many / each)
        .map(|day| another_day(100 + day as u8, ISSUED, ISSUED + 40_000))
        .collect();
    for index in 0..many {
        let (key, certificate) = &days[usize::from(index / each)];
        let order = numbered(index, true).sign(key).unwrap();
        let desk = desk_of(certificate, ISSUED + u64::from(index));
        let taken = desk.take(&order, &mut memory).unwrap();
        assert!(matches!(taken.follows(), Follows::AMissingOne(_)));
    }
    let (key, certificate) = days.last().unwrap();
    let desk = desk_of(certificate, ISSUED + u64::from(many));
    let refused = |order: OrderDraft, memory: &mut Disk| {
        let order = order.sign(key).unwrap();
        desk.take(&order, memory).unwrap_err()
    };
    let next = numbered(many, false);
    assert_eq!(refused(next, &mut memory), Refusal::MemoryFull);
    // The first that was missing isn't forgotten.
    let first = OrderDraft {
        number: numbered(0, true).previous.unwrap(),
        ..later(u64::from(many), 0)
    };
    assert_eq!(refused(first, &mut memory), Refusal::NotDoneBefore);
    // Joining makes no room, whatever the other place has.
    memory.second = Disk::connected(ISSUED).second;
    memory.join(Kept::join).unwrap();
    let next = numbered(many + 1, false);
    assert_eq!(refused(next, &mut memory), Refusal::MemoryFull);
}

/// Whoever has an old day key can still sign with it, and its certificate has a good signature.
#[test]
fn a_flood_signed_by_a_day_key_that_is_over_doesnt_shut_the_owner_out() {
    let (old, certificate) = another_day(9, ISSUED - 40_000, ISSUED - 100);
    let size = |memory: &Disk| memory.first.as_ref().unwrap().len();
    // Issued while it held, before that, after it, and far ahead.
    for issued in [ISSUED - 101, ISSUED - 50_000, ISSUED, ISSUED + 1_000_000] {
        for clock in [ISSUED + 5, ISSUED - 80_000] {
            let mut memory = Disk::connected(ISSUED);
            let before = size(&memory);
            // As many as would fill it, once. For the others a few show that they leave nothing.
            let fills = issued < ISSUED && issued > ISSUED - 40_000 && clock > ISSUED;
            let many = if fills { MAX_NOT_DONE + 1 } else { 3 };
            for index in 0..u16::try_from(many).unwrap() {
                let order = OrderDraft {
                    issued: time(issued),
                    expires: time(issued + 600),
                    ..numbered(index, true)
                };
                let order = order.sign(&old).unwrap();
                let taken = desk_of(&certificate, clock).take(&order, &mut memory);
                assert!(taken.is_err());
            }
            assert_eq!(size(&memory), before);
            assert_eq!(at(ISSUED + 5, &draft(), &mut memory), Ok(Follows::First));
        }
    }
}

#[test]
fn a_flood_of_a_kind_that_the_certificate_leaves_out_leaves_nothing() {
    let only_steer = certify(&DayCertDraft {
        kinds: DayKinds::new(&[Kind::Steer]).unwrap(),
        ..certificate_draft()
    });
    let mut memory = Disk::default();
    let before = memory.first.as_ref().unwrap().len();
    let order = draft().sign(&day_key()).unwrap();
    let refused = desk_of(&only_steer, ISSUED + 5).take(&order, &mut memory);
    assert_eq!(refused.err(), Some(Refusal::KindNotAllowed(Kind::Order)));
    assert_eq!(memory.first.as_ref().unwrap().len(), before);
}

/// The clock was ahead, so a good certificate seemed over. That no stays one.
#[test]
fn a_no_for_a_certificate_that_was_over_stays_one_when_the_clock_goes_back() {
    let ahead = CERTIFICATE_ISSUED + 50_000;
    let mut memory = Disk::default();
    let old_place = memory.first.clone();
    assert_eq!(
        at(ahead, &draft(), &mut memory),
        Err(Refusal::CertificateOver)
    );
    let set_right = |memory: &mut Disk| {
        let set = |kept: &mut Kept| kept.set_clock_right(time(ISSUED + 5));
        memory.change(set).unwrap();
    };
    let refused = at(ISSUED + 5, &draft(), &mut memory);
    assert!(matches!(refused, Err(Refusal::ClockWentBack { .. })));
    set_right(&mut memory);
    let over = Err(Refusal::CertificateOver);
    assert_eq!(at(ISSUED + 5, &draft(), &mut memory), over);
    note_the_time(&mut memory, time(ISSUED + 6)).unwrap();
    assert_eq!(at(ISSUED + 6, &draft(), &mut memory), over);
    // Whichever of the two places is the old one.
    for first_is_old in [true, false] {
        *memory.place(usize::from(!first_is_old)) = old_place.clone();
        memory.join(Kept::join).unwrap();
        assert_eq!(at(ISSUED + 6, &draft(), &mut memory), over);
    }
    // The owner proves anew that it's them, and goes on.
    let (key, certificate) = another_day(9, ISSUED, ISSUED + 12 * 60 * 60);
    let order = later(1, 1).sign(&key).unwrap();
    let taken = desk_of(&certificate, ISSUED + 6).take(&order, &mut memory);
    assert!(taken.is_ok());
}

/// The same for one that came while the clock was behind, when its certificate was over by the
/// latest time.
#[test]
fn a_no_while_the_clock_was_behind_stays_one_too() {
    let mut memory = Disk::default();
    note_the_time(&mut memory, time(CERTIFICATE_ISSUED + 50_000)).unwrap();
    let refused = at(ISSUED + 5, &draft(), &mut memory);
    assert!(matches!(refused, Err(Refusal::ClockWentBack { .. })));
    let set = |kept: &mut Kept| kept.set_clock_right(time(ISSUED + 5));
    memory.change(set).unwrap();
    let again = at(ISSUED + 5, &draft(), &mut memory);
    assert_eq!(again, Err(Refusal::CertificateOver));
}

/// A key in wrong hands that still holds: it can order, but it shuts nobody out for longer.
#[test]
fn a_flood_signed_by_a_day_key_that_holds_ends_only_that_key() {
    let (stolen, certificate) = another_day(9, ISSUED, ISSUED + 40_000);
    let refuse = Desk {
        last_said: LastSaid::Nothing,
        ..desk_of(&certificate, ISSUED + 5)
    };
    let take = desk_of(&certificate, ISSUED + 5);
    let size = |memory: &Disk| memory.first.as_ref().unwrap().len();
    let mut memory = Disk::default();
    let before = size(&memory);
    let many = u16::try_from(3 * MAX_NOT_DONE_PER_KEY).unwrap();
    let flood = |index| OrderDraft {
        issued: time(ISSUED + 500),
        expires: time(ISSUED + 1_100),
        ..numbered(index, true)
    };
    for index in 0..many {
        let order = flood(index).sign(&stolen).unwrap();
        assert!(refuse.take(&order, &mut memory).is_err());
    }
    // One line for the key is all that's left, and none of them is done. Nor after joining with a
    // place that doesn't know of it.
    assert!(size(&memory) < before + 100);
    let fresh = Disk::default().second;
    for place in [None, Some(0), Some(1)] {
        if let Some(place) = place {
            memory.place(place).clone_from(&fresh);
            memory.join(Kept::join).unwrap();
        }
        for index in [0, 1, many - 1] {
            let order = flood(index).sign(&stolen).unwrap();
            let refused = take.take(&order, &mut memory).err();
            assert_eq!(refused, Some(Refusal::DayKeySpent));
        }
    }
    assert_eq!(at(ISSUED + 5, &draft(), &mut memory), Ok(Follows::First));
}

/// Orders that are taken can fill the list as well, by naming ones before them that never were.
#[test]
fn a_day_key_can_name_only_so_many_missing_ones() {
    let (stolen, certificate) = another_day(9, ISSUED, ISSUED + 40_000);
    let mut memory = Disk::default();
    let each = u16::try_from(MAX_NOT_DONE_PER_KEY).unwrap();
    for index in 0..each + 5 {
        let order = numbered(index, true).sign(&stolen).unwrap();
        let desk = desk_of(&certificate, ISSUED + u64::from(index));
        let refused = desk.take(&order, &mut memory).err();
        let expected = (index >= each).then_some(Refusal::DayKeySpent);
        assert_eq!(refused, expected, "{index}");
    }
    // The owner's own key goes on, and the missing ones stay so for every key.
    let now = ISSUED + 300;
    let missing = OrderDraft {
        number: numbered(0, true).previous.unwrap(),
        ..later(299, 0)
    };
    assert_eq!(at(now, &missing, &mut memory), Err(Refusal::NotDoneBefore));
    assert!(at(now, &later(300, 1), &mut memory).is_ok());
}

#[test]
fn refused_orders_are_forgotten_once_a_newer_one_rules_them_out() {
    let mut memory = Disk::default();
    let refuse = Desk {
        last_said: LastSaid::Nothing,
        ..Desk::default()
    };
    let size = |memory: &Disk| memory.first.as_ref().unwrap().len();
    assert!(at(ISSUED + 5, &later(0, 1), &mut memory).is_ok());
    let before = size(&memory);
    let order = after(1, 2, Some(1)).sign(&day_key()).unwrap();
    assert!(refuse.take(&order, &mut memory).is_err());
    assert!(size(&memory) > before);
    // It's named as missing, and yet not kept for good.
    let next = at(ISSUED + 5, &after(2, 3, Some(2)), &mut memory);
    assert_eq!(next, Ok(missing(2)));
    assert_eq!(size(&memory), before);
}

/// What `Kept::join` makes of `first` and `second`.
fn joined(first: &Disk, second: &Disk) -> Disk {
    let mut both = Disk {
        first: first.first.clone(),
        second: second.first.clone(),
        full: false,
        stops: false,
    };
    assert!(both.first != both.second);
    both.join(Kept::join).unwrap();
    both
}

#[test]
fn joined_places_refuse_what_either_refuses() {
    let now = ISSUED + 5;
    // One place knows of 1 and that 5 is missing, the other of 2 and that 6 was refused, all of
    // the same second.
    let mut one = Disk::default();
    assert!(at(now, &after(0, 1, Some(5)), &mut one).is_ok());
    let mut other = Disk::default();
    assert!(at(now, &after(0, 2, None), &mut other).is_ok());
    let refused = at(now, &after(700, 6, Some(2)), &mut other);
    assert_eq!(refused, Err(Refusal::FromTheFuture));
    for mut both in [joined(&one, &other), joined(&other, &one)] {
        for number in [1, 2] {
            let refused = at(now, &after(0, number, None), &mut both);
            assert_eq!(refused, Err(Refusal::UsedBefore));
        }
        for previous in [None, Some(1), Some(2)] {
            // Nobody can say which came last in that second.
            let number = 7 + previous.unwrap_or_default();
            let refused = at(now, &after(0, number, previous), &mut both);
            assert_eq!(refused, Err(Refusal::OutOfOrder));
        }
        for number in [5, 6] {
            let refused = at(now, &after(3, number, None), &mut both);
            assert_eq!(refused, Err(Refusal::NotDoneBefore));
        }
        let next = at(now, &after(3, 10, Some(2)), &mut both);
        assert_eq!(next, Ok(Follows::TheLastTaken));
    }
}

#[test]
fn joined_places_keep_the_latest_clock_and_the_newest_order() {
    let mut clock = Disk::default();
    note_the_time(&mut clock, time(ISSUED + 700)).unwrap();
    let mut newest = Disk::default();
    assert!(at(ISSUED + 60, &later(50, 1), &mut newest).is_ok());
    for mut both in [joined(&clock, &newest), joined(&newest, &clock)] {
        let refused = at(ISSUED + 60, &later(55, 2), &mut both);
        assert!(matches!(refused, Err(Refusal::ClockWentBack { .. })));
        let clear = |kept: &mut Kept| kept.set_clock_right(time(ISSUED + 60));
        both.change(clear).unwrap();
        let refused = at(ISSUED + 60, &later(49, 3), &mut both);
        assert!(matches!(refused, Err(Refusal::NewerTaken { .. })));
    }
}

#[test]
fn only_a_stop_between_the_saves_is_mended_without_asking() {
    let start = Kept::after_a_stop_between_saves;
    let mut memory = Disk::default();
    let old = memory.first.clone();
    memory.stops = true;
    let lost = at(ISSUED + 5, &draft(), &mut memory);
    assert_eq!(lost, Err(Refusal::MemoryUnavailable));
    memory.stops = false;
    let refused = at(ISSUED + 5, &draft(), &mut memory);
    assert_eq!(refused, Err(Refusal::MemoryPlacesDiffer));
    memory.join(start).unwrap();
    // It was lost, and isn't done now.
    let refused = at(ISSUED + 5, &draft(), &mut memory);
    assert_eq!(refused, Err(Refusal::UsedBefore));
    // The same places are fine, and nothing is asked.
    memory.join(start).unwrap();

    // Two saves behind, the second ahead, or one gone: that's for the owner.
    let new = memory.first.clone();
    for (first, second, why) in [
        (&new, &old, MemoryError::PlacesDiffer),
        (&old, &new, MemoryError::PlacesDiffer),
        (&new, &None, MemoryError::Unavailable),
        (&None, &new, MemoryError::Unavailable),
    ] {
        let mended = start(first.as_deref(), second.as_deref());
        assert_eq!(mended, Err(why));
        if why == MemoryError::Unavailable {
            let joined = Kept::join(first.as_deref(), second.as_deref());
            assert_eq!(joined, Err(why));
        }
    }
    // One save apart, but the wrong way round.
    let mut ahead = memory;
    let behind = ahead.first.clone();
    note_the_time(&mut ahead, time(ISSUED + 9)).unwrap();
    let mended = start(behind.as_deref(), ahead.first.as_deref());
    assert_eq!(mended, Err(MemoryError::PlacesDiffer));
    assert!(start(ahead.first.as_deref(), behind.as_deref()).is_ok());
}
