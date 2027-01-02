//! Each order things can happen in, with no clock but the one told.

use super::*;

/// The one who makes the offers, having the lower id, and the other.
fn two() -> (UserId, UserId) {
    let id = |n: u128| UserId::from_uuid(uuid::Uuid::from_u128(n));
    (id(1), id(2))
}

fn room(n: u128) -> ChannelId {
    ChannelId::from_uuid(uuid::Uuid::from_u128(0x100 + n))
}

fn call(them: UserId) -> Situation {
    Situation {
        room: Some(room(1)),
        them: Some(them),
        up: true,
        away: false,
    }
}

/// `me` in a call with `them` that is up and was offered a direct connection.
fn offered(me: UserId, them: UserId, now: Instant) -> (Course, Vec<Do>) {
    let mut course = Course::new(me);
    assert_eq!(course.follow(call(them), now), []);
    let acts = course.offered(room(1), now);
    (course, acts)
}

fn answer(id: SignalId) -> Signal {
    Signal::new(id, SignalKind::Answer, "answer".into())
}

fn offer(n: u64) -> Signal {
    Signal::new(SignalId::of(n), SignalKind::Offer, format!("offer {n}"))
}

/// The try and id of the only thing to do: an offer.
fn the_offer(acts: Vec<Do>) -> (DirectTry, SignalId) {
    match acts.as_slice() {
        [Do::Offer(the_try, id, _)] => (*the_try, *id),
        other => panic!("not one offer: {other:?}"),
    }
}

/// Whoever offers, up to listening directly.
fn listening(now: Instant) -> (Course, DirectTry, Instant) {
    let (me, them) = two();
    let (mut course, acts) = offered(me, them, now);
    let (the_try, id) = the_offer(acts);
    course.signal(room(1), them, answer(id), now);
    course.news(the_try, DirectNews::Works, now);
    let at = now + LISTEN_AFTER;
    assert_eq!(course.due(at), [Do::Listen(the_try)]);
    (course, the_try, at)
}

const MOMENT: Duration = Duration::from_millis(1);

#[test]
fn the_lower_id_offers_the_other_answers_and_both_listen_once_it_works() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut a, acts) = offered(low, high, now);
    let (a_try, id) = the_offer(acts);
    let (mut b, acts) = offered(high, low, now);
    assert_eq!(acts, [], "the other one waits for it");

    let sent = Signal::new(id, SignalKind::Offer, "offer".into());
    let pair = Pair {
        room: room(1),
        them: low,
    };
    let b_try = DirectTry(1);
    assert_eq!(
        b.signal(room(1), low, sent, now),
        [Do::Answer(b_try, id, pair, "offer".into())]
    );
    assert_eq!(
        a.signal(room(1), high, answer(id), now),
        [Do::Accept(a_try, "answer".into())]
    );
    for (course, the_try) in [(&mut a, a_try), (&mut b, b_try)] {
        assert_eq!(course.news(the_try, DirectNews::Works, now), []);
        assert_eq!(course.due(now + LISTEN_AFTER - MOMENT), [], "not at once");
        assert_eq!(course.wake_at(), Some(now + LISTEN_AFTER));
        assert_eq!(course.due(now + LISTEN_AFTER), [Do::Listen(the_try)]);
        assert_eq!(course.wake_at(), None, "said once");
        assert_eq!(course.due(now + LISTEN_AFTER * 2), []);
    }
}

#[test]
fn nothing_happens_unless_the_server_offered_it() {
    let now = Instant::now();
    let (low, high) = two();
    let mut a = Course::new(low);
    assert_eq!(a.follow(call(high), now), []);
    assert_eq!(a.wake_at(), None);
    // Their offer alone isn't the server's word.
    let mut b = Course::new(high);
    b.follow(call(low), now);
    assert_eq!(b.signal(room(1), low, offer(1), now), []);
    assert!(matches!(b.offered(room(1), now)[..], [Do::Answer(..)]));
    // Offered for another conversation's call: nothing here.
    let mut c = Course::new(low);
    c.follow(call(high), now);
    assert_eq!(c.offered(room(2), now), []);
}

#[test]
fn an_offer_that_comes_before_the_call_is_up_is_answered_once_it_is() {
    let now = Instant::now();
    let (low, high) = two();
    let mut b = Course::new(high);
    let connecting = Situation {
        up: false,
        ..call(low)
    };
    b.follow(connecting, now);
    b.offered(room(1), now);
    assert_eq!(b.signal(room(1), low, offer(1), now), []);
    assert_eq!(
        b.signal(room(1), low, offer(2), now),
        [],
        "the latest counts"
    );
    let acts = b.follow(call(low), now);
    assert!(
        matches!(&acts[..], [Do::Answer(_, _, _, sdp)] if sdp == "offer 2"),
        "{acts:?}"
    );
}

#[test]
fn withdrawn_between_offer_and_answer_ends_it_and_the_answer_comes_to_nothing() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut a, acts) = offered(low, high, now);
    let (the_try, id) = the_offer(acts);
    assert_eq!(a.withdrawn(room(2)), [], "another call's");
    assert_eq!(a.withdrawn(room(1)), [Do::Close]);
    assert_eq!(a.signal(room(1), high, answer(id), now), []);
    assert_eq!(a.news(the_try, DirectNews::Works, now), []);
    assert_eq!(a.wake_at(), None, "not tried again by itself");

    // For the one who answers: before their offer comes, and after.
    let (mut b, _) = offered(high, low, now);
    b.withdrawn(room(1));
    assert_eq!(b.signal(room(1), low, offer(1), now), []);
    let (mut b, _) = offered(high, low, now);
    b.signal(room(1), low, offer(1), now);
    assert_eq!(b.withdrawn(room(1)), [Do::Close]);
}

#[test]
fn called_off_while_connecting_it_ends_at_once_and_is_tried_again_after_a_wait() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut a, acts) = offered(low, high, now);
    let (_, id) = the_offer(acts);
    assert_eq!(a.call_off(now), [Do::Close]);
    assert_eq!(a.signal(room(1), high, answer(id), now), [], "too late");
    assert_eq!(a.wake_at(), Some(now + FIRST_WAIT));
    let (the_try, _) = the_offer(a.due(now + FIRST_WAIT));
    // It wasn't allowed: that was the last try.
    let later = now + FIRST_WAIT;
    assert_eq!(a.failed(the_try, Unmade::NotAllowed, later), [Do::Close]);
    assert_eq!(a.wake_at(), None);

    // The other one drops the offer that came, too, and waits for a new one.
    let mut b = Course::new(high);
    b.follow(call(low), now);
    b.signal(room(1), low, offer(1), now);
    b.call_off(now);
    assert_eq!(b.offered(room(1), now), []);
}

#[test]
fn the_call_ending_mid_setup_leaves_nothing_of_it() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut a, acts) = offered(low, high, now);
    let (the_try, id) = the_offer(acts);
    let left = Situation {
        room: None,
        them: None,
        up: false,
        away: false,
    };
    assert_eq!(a.follow(left, now), [Do::Close]);
    assert_eq!(a.failed(the_try, Unmade::Failed, now), []);
    // In a new call with the same person, the answer from the last one is no answer.
    a.follow(call(high), now);
    assert_eq!(a.wake_at(), None, "not offered in this call");
    let (_, new) = the_offer(a.offered(room(1), now));
    assert_ne!(new, id);
    assert_eq!(a.signal(room(1), high, answer(id), now), []);
    assert_eq!(a.signal(room(1), high, answer(new), now).len(), 1);
}

#[test]
fn a_call_that_dropped_and_came_back_starts_again() {
    let now = Instant::now();
    let (mut a, _, at) = listening(now);
    a.call_over();
    assert_eq!(a.wake_at(), None);
    the_offer(a.follow(call(two().1), at));
}

#[test]
fn a_third_person_ends_it_and_it_stays_ended_when_they_leave() {
    let now = Instant::now();
    let (mut a, _, at) = listening(now);
    let three = Situation {
        them: None,
        ..call(two().1)
    };
    assert_eq!(a.follow(three, at), [Do::Close]);
    assert_eq!(a.follow(call(two().1), at), [], "until it's offered again");
    the_offer(a.offered(room(1), at));
}

#[test]
fn someone_else_in_their_place_gets_nothing_of_it() {
    let now = Instant::now();
    let (low, high) = two();
    let third = UserId::from_uuid(uuid::Uuid::from_u128(3));
    let (mut a, acts) = offered(low, high, now);
    let (_, id) = the_offer(acts);
    assert_eq!(a.signal(room(1), third, answer(id), now), []);
    assert_eq!(
        a.signal(room(2), high, answer(id), now),
        [],
        "another call's"
    );
    let (mut b, _) = offered(high, low, now);
    let zero = UserId::from_uuid(uuid::Uuid::from_u128(0));
    assert_eq!(b.signal(room(1), zero, offer(1), now), []);
}

#[test]
fn an_offer_is_taken_once_and_an_answer_once() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut b, _) = offered(high, low, now);
    assert_eq!(b.signal(room(1), low, offer(1), now).len(), 1);
    assert_eq!(b.signal(room(1), low, offer(1), now), [], "replayed");
    let now = now + BETWEEN_OFFERS;
    let acts = b.signal(room(1), low, offer(2), now);
    assert!(matches!(acts[..], [Do::Close, Do::Answer(..)]), "{acts:?}");
    // Nor in a later call with them.
    b.follow(
        Situation {
            room: None,
            them: None,
            up: false,
            away: false,
        },
        now,
    );
    b.follow(call(low), now);
    b.offered(room(1), now);
    assert_eq!(b.signal(room(1), low, offer(1), now), []);
    assert_eq!(b.signal(room(1), low, offer(2), now), []);

    let (mut a, acts) = offered(low, high, now);
    let (_, id) = the_offer(acts);
    assert_eq!(a.signal(room(1), high, answer(id), now).len(), 1);
    assert_eq!(a.signal(room(1), high, answer(id), now), [], "replayed");
}

#[test]
fn the_wrong_side_can_neither_offer_nor_answer() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut a, _) = offered(low, high, now);
    assert_eq!(a.signal(room(1), high, offer(1), now), []);
    let (mut b, _) = offered(high, low, now);
    b.signal(room(1), low, offer(1), now);
    assert_eq!(b.signal(room(1), low, answer(SignalId::of(1)), now), []);
}

#[test]
fn a_path_that_goes_quiet_is_listened_to_again_after_longer_each_time() {
    let now = Instant::now();
    let (mut a, the_try, mut at) = listening(now);
    for wait in [FIRST_WAIT, FIRST_WAIT * 2, FIRST_WAIT * 4] {
        assert_eq!(a.news(the_try, DirectNews::Quiet, at), []);
        assert_eq!(a.wake_at(), None, "the engine went back by itself");
        a.news(the_try, DirectNews::Works, at);
        assert_eq!(a.wake_at(), Some(at + wait));
        at += wait;
        assert_eq!(a.due(at), [Do::Listen(the_try)]);
    }
    // It held for a while: the waits start over.
    at += HOLDS;
    a.news(the_try, DirectNews::Quiet, at);
    a.news(the_try, DirectNews::Works, at);
    assert_eq!(a.wake_at(), Some(at + FIRST_WAIT));
}

/// As on a computer too busy for it at first. It's there, so nothing is made anew.
#[test]
fn a_path_that_is_there_before_it_works_is_waited_for() {
    let now = Instant::now();
    let (me, them) = two();
    let (mut a, acts) = offered(me, them, now);
    let (the_try, id) = the_offer(acts);
    a.signal(room(1), them, answer(id), now);
    assert_eq!(a.news(the_try, DirectNews::Quiet, now), []);
    assert_eq!(a.due(now + TRY_FOR), []);
    let at = now + TRY_FOR * 2;
    a.news(the_try, DirectNews::Works, at);
    assert_eq!(a.due(at + FIRST_WAIT), [Do::Listen(the_try)]);
}

/// As when a replaced microphone takes the voice out of the room for a moment.
#[test]
fn a_connection_that_is_over_is_made_again_after_longer_each_time() {
    let now = Instant::now();
    let (mut a, mut the_try, mut at) = listening(now);
    for wait in [FIRST_WAIT, FIRST_WAIT * 2, FIRST_WAIT * 4] {
        assert_eq!(a.news(the_try, DirectNews::Over, at), [], "it's gone");
        assert_eq!(a.due(at + wait - MOMENT), []);
        at += wait;
        let (next, id) = the_offer(a.due(at));
        assert_ne!(next, the_try);
        assert_eq!(a.news(the_try, DirectNews::Works, at), [], "the last one's");
        the_try = next;
        a.signal(room(1), two().1, answer(id), at);
        a.news(the_try, DirectNews::Works, at);
        at += LISTEN_AFTER;
        assert_eq!(a.due(at), [Do::Listen(the_try)]);
    }
    // Quiet and then over is one setback, not two.
    at += HOLDS;
    a.news(the_try, DirectNews::Quiet, at);
    a.news(the_try, DirectNews::Over, at);
    assert_eq!(a.wake_at(), Some(at + FIRST_WAIT));
}

/// They could change what you hear every other second that way, on purpose or not.
#[test]
fn who_offers_again_and_again_is_listened_to_after_longer_each_time() {
    let mut at = Instant::now();
    let (low, high) = two();
    let (mut b, _) = offered(high, low, at);
    let mut offers = 0;
    let mut works_in = |b: &mut Course, at: Instant| {
        offers += 1;
        let acts = b.signal(room(1), low, offer(offers), at);
        let Some(Do::Answer(the_try, ..)) = acts.last() else {
            panic!("answered: {acts:?}");
        };
        b.news(*the_try, DirectNews::Works, at);
        b.wake_at().unwrap() - at
    };
    for wait in [LISTEN_AFTER, FIRST_WAIT, FIRST_WAIT * 2, FIRST_WAIT * 4] {
        assert_eq!(works_in(&mut b, at), wait);
        at += BETWEEN_OFFERS;
    }
    // One that holds makes good for those before it.
    at += FIRST_WAIT * 4;
    assert!(matches!(b.due(at)[..], [Do::Listen(_)]));
    at += HOLDS;
    assert_eq!(works_in(&mut b, at), FIRST_WAIT);
}

/// Each costs a request and a new connection, and the server passes on 30 in a minute.
#[test]
fn their_offers_are_taken_with_a_wait_between_them_and_only_the_latest() {
    let start = Instant::now();
    let (low, high) = two();
    let (mut b, _) = offered(high, low, start);
    let mut taken = Vec::new();
    let mut look = |acts: Vec<Do>, at: Instant| {
        for act in acts {
            if let Do::Answer(_, id, ..) = act {
                taken.push((id, at - start));
            }
        }
    };
    let second = Duration::from_secs(1);
    for n in 0..12 {
        let at = start + second * n;
        look(b.due(at), at);
        look(b.signal(room(1), low, offer(n.into()), at), at);
    }
    assert_eq!(
        taken,
        [
            (SignalId::of(0), Duration::ZERO),
            (SignalId::of(4), BETWEEN_OFFERS),
            (SignalId::of(9), BETWEEN_OFFERS * 2),
        ]
    );
}

#[test]
fn an_offer_that_waits_its_turn_is_taken_by_itself_or_goes_with_the_call() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut b, _) = offered(high, low, now);
    b.signal(room(1), low, offer(1), now);
    assert_eq!(b.signal(room(1), low, offer(2), now + MOMENT), []);
    let turn = now + BETWEEN_OFFERS;
    assert_eq!(b.wake_at(), Some(turn));
    assert_eq!(b.due(turn - MOMENT), []);
    let acts = b.due(turn);
    assert!(matches!(acts[..], [Do::Close, Do::Answer(..)]), "{acts:?}");

    assert_eq!(b.signal(room(1), low, offer(3), turn + MOMENT), []);
    assert_eq!(b.withdrawn(room(1)), [Do::Close]);
    assert_eq!(b.wake_at(), None);
    assert_eq!(b.due(turn + BETWEEN_OFFERS), []);
}

#[test]
fn an_offer_nobody_answers_is_given_up_and_made_again() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut a, _) = offered(low, high, now);
    assert_eq!(a.due(now + TRY_FOR), [Do::Close]);
    assert_eq!(a.wake_at(), Some(now + TRY_FOR + FIRST_WAIT));
    // The one who answers makes none of its own.
    let (mut b, _) = offered(high, low, now);
    b.signal(room(1), low, offer(1), now);
    assert_eq!(b.due(now + TRY_FOR), [Do::Close]);
    assert_eq!(b.wake_at(), None);
}

#[test]
fn the_waits_have_an_end() {
    assert_eq!(wait_after(1), FIRST_WAIT);
    assert_eq!(wait_after(2), FIRST_WAIT * 2);
    assert_eq!(wait_after(30), LONGEST_WAIT);
    assert_eq!(wait_after(u32::MAX), LONGEST_WAIT);
}

/// As this device hears when its connection to the server is back.
#[test]
fn what_is_still_offered_starts_nothing_again_that_is_there() {
    let now = Instant::now();
    let (mut a, _, at) = listening(now);
    assert_eq!(a.still_offered(room(1), at), []);
    assert_eq!(a.withdrawn(room(1)), [Do::Close]);
    // One that had missed it begins.
    the_offer(a.still_offered(room(1), at));
}

/// They hear that it may as the seat is given, and can offer before its answer is here.
#[test]
fn an_answer_with_the_seat_ends_nothing_begun_since_it_was_asked_for() {
    let start = Instant::now();
    let (low, high) = two();
    let (mut b, _) = offered(high, low, start);
    b.signal(room(1), low, offer(1), start);

    // From before: their device makes a new one.
    let asked = start + BETWEEN_OFFERS;
    let acts = b.offered_with_seat(room(1), asked, asked);
    assert_eq!(acts, [Do::Close]);

    let at = asked + MOMENT;
    let acts = b.signal(room(1), low, offer(2), at);
    assert!(matches!(acts[..], [Do::Answer(..)]), "{acts:?}");
    assert_eq!(b.offered_with_seat(room(1), asked, at + MOMENT), []);
    assert_eq!(b.withdrawn(room(1)), [Do::Close], "it went on till then");
    // One that was withdrawn meanwhile is a new one.
    assert_eq!(b.offered_with_seat(room(1), asked, at + MOMENT), []);
    let turn = at + BETWEEN_OFFERS;
    let acts = b.signal(room(1), low, offer(3), turn);
    assert!(matches!(acts[..], [Do::Answer(..)]), "{acts:?}");
}

#[test]
fn an_offer_waits_until_the_room_is_back_and_the_latest_counts() {
    let now = Instant::now();
    let (low, high) = two();
    let (mut b, _) = offered(high, low, now);
    b.signal(room(1), low, offer(1), now);
    b.news(DirectTry(1), DirectNews::Works, now);
    let now = now + BETWEEN_OFFERS;
    let away = Situation {
        away: true,
        ..call(low)
    };
    assert_eq!(b.follow(away, now), []);
    assert_eq!(b.signal(room(1), low, offer(2), now), []);
    assert_eq!(b.signal(room(1), low, offer(3), now), []);
    let acts = b.follow(call(low), now);
    assert!(
        matches!(&acts[..], [Do::Close, Do::Answer(DirectTry(2), id, ..)] if *id == SignalId::of(3)),
        "{acts:?}"
    );
    assert_eq!(b.follow(call(low), now), [], "once");
}

/// Whether it may still go direct is the server's to say, and it's away.
#[test]
fn while_the_server_isnt_sure_what_there_is_goes_on_and_nothing_begins() {
    let now = Instant::now();
    let (low, high) = two();
    // Their second offer waits its turn, and is due while the server is away.
    let (mut b, _) = offered(high, low, now);
    b.signal(room(1), low, offer(1), now);
    b.news(DirectTry(1), DirectNews::Works, now);
    assert_eq!(b.signal(room(1), low, offer(2), now), []);
    b.sure(false);
    assert_eq!(b.wake_at(), Some(now + LISTEN_AFTER));
    let later = now + BETWEEN_OFFERS;
    assert_eq!(b.due(later), [Do::Listen(DirectTry(1))], "it goes on");
    assert_eq!((b.wake_at(), b.due(later)), (None, vec![]));
    let mut restarted = b;
    restarted.restarted();
    for sure in [false, true] {
        restarted.sure(sure);
        assert_eq!(restarted.follow(call(low), later), [], "it was let go of");
    }

    // The next try waits, and so does one offered before it's known who is there.
    let (mut a, the_try, at) = listening(now);
    a.news(the_try, DirectNews::Over, at);
    a.sure(false);
    let due = at + FIRST_WAIT;
    assert_eq!((a.wake_at(), a.due(due)), (None, vec![]));
    assert_eq!(a.offered(room(1), due), []);
    assert_eq!((a.wake_at(), a.due(due)), (None, vec![]));
    a.sure(true);
    assert_eq!(a.wake_at(), Some(due));
    the_offer(a.due(due));
}
