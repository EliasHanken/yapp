use yapp_protocol::http::VoiceStateDto;

use super::super::{VoiceChoice, Voices};
use super::*;

fn seat(user_id: UserId, channel_id: ChannelId, self_mute: bool, self_deaf: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id,
        channel_id,
        self_mute,
        self_deaf,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

/// The gateway is up and says where everyone sits, and whether your seat is `here`.
fn online(voices: &Voices, me: UserId, seat: VoiceStateDto, here: bool) -> Seat {
    voices.connected();
    voices.replace(me, vec![seat]);
    said(voices, me, here.then_some(seat.channel_id))
}

/// As [`seat_said`].
fn said(voices: &Voices, me: UserId, here: Option<ChannelId>) -> Seat {
    voices.said(me, here)
}

#[test]
fn a_seat_from_before_the_start_is_given_back_with_its_mute_kept() {
    for (mute, deaf) in [(false, false), (true, false), (true, true)] {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        let given_back = online(&voices, me, seat(me, room, mute, deaf), true);
        assert_eq!(given_back, Seat::FromBefore(room));
        assert_eq!(voices.here(), None);
        assert_eq!(voices.of(me), None);
        assert!(voices.seat_unwanted());
        let wanted = VoiceChoice {
            self_mute: mute,
            self_deaf: deaf,
        };
        assert_eq!(voices.choice(), wanted);

        voices.set_here(None);
        assert!(!voices.seat_unwanted(), "the server let go of it");
    }
}

#[test]
fn joining_before_its_given_back_keeps_the_new_seat() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    online(&voices, me, seat(me, room, false, false), true);
    let ticket = voices.begin_join(room);
    assert!(!voices.seat_unwanted());
    let mine = seat(me, room, false, false);
    voices.joined_room(me, room, vec![mine], None, ticket);
    assert!(!voices.seat_unwanted());
    assert_eq!(voices.here(), Some(room));
}

/// The connection drops before the server has let go: back online it's still not a call.
#[test]
fn it_stays_given_back_through_a_lost_connection() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    online(&voices, me, seat(me, room, false, false), true);
    voices.forget();
    online(&voices, me, seat(me, room, false, false), true);
    assert_eq!(voices.here(), None);
    assert!(voices.seat_unwanted());
}

/// An app that lived on is still in its call, however its seat came to be.
#[test]
fn a_reconnect_goes_on_with_the_call() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    let elsewhere = seat(UserId::new(), room, false, false);
    assert_eq!(online(&voices, me, elsewhere, false), Seat::AsSaid);
    let mine = seat(me, room, false, false);
    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![mine], None, ticket);
    voices.forget();
    assert_eq!(online(&voices, me, mine, true), Seat::AsSaid);
    assert_eq!(voices.here(), Some(room));
}

/// A join pressed before the first word on seats was asked for, also when its answer is
/// lost after that word.
#[test]
fn a_join_pressed_while_starting_counts() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    let ticket = voices.begin_join(room);
    let mine = seat(me, room, false, false);
    assert_eq!(online(&voices, me, mine, true), Seat::AsSaid);
    assert!(voices.came_in(room, &ticket));
    voices.join_ended(room, &ticket);
    assert_eq!(voices.here(), Some(room));
}

/// Both copies of the app have the one seat. The second leaves it be, through a lost
/// connection and wherever the first goes, until you join here.
#[test]
fn a_second_copy_is_in_a_call_only_once_you_join_there() {
    let (me, room, other) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    voices.beside_another();
    let mine = seat(me, room, false, false);
    assert_eq!(online(&voices, me, mine, true), Seat::NotOurs);
    assert_eq!(voices.of(me), Some(mine), "you're in it, over there");
    voices.forget();
    assert_eq!(online(&voices, me, mine, true), Seat::NotOurs);
    voices.joined(me, seat(me, other, false, false));
    assert_eq!(said(&voices, me, Some(other)), Seat::NotOurs);
    assert_eq!(voices.here(), None);

    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![mine], None, ticket);
    assert_eq!(said(&voices, me, Some(room)), Seat::AsSaid);
    assert_eq!(voices.here(), Some(room));
}

/// The gateway is up, and said that you have no seat.
fn up(voices: &Voices, me: UserId) {
    voices.connected();
    voices.replace(me, Vec::new());
    said(voices, me, None);
}

/// The app gave up on joining `room`, on which the server never answered.
fn couldnt_join(voices: &Voices, room: ChannelId) {
    let ticket = voices.begin_join(room);
    assert!(voices.join_ended(room, &ticket));
}

#[test]
fn a_seat_from_a_join_given_up_on_is_given_back_each_time() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    couldnt_join(&voices, room);
    for _ in 0..2 {
        assert_eq!(said(&voices, me, Some(room)), Seat::Late(room));
        assert_eq!(voices.here(), None);
        assert!(voices.seat_unwanted());
        assert_eq!(said(&voices, me, None), Seat::AsSaid);
        assert!(!voices.seat_unwanted(), "it's gone, or elsewhere");
    }
    voices.begin_join(room);
    assert_eq!(said(&voices, me, Some(room)), Seat::AsSaid);
    assert_eq!(voices.here(), Some(room));
}

/// You're in the room you asked for since: its word is still on its way, behind the late one.
#[test]
fn a_late_seat_doesnt_take_you_out_of_the_room_you_joined_since() {
    let (me, late, room) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    couldnt_join(&voices, late);
    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
    voices.joined(me, seat(me, late, false, false));
    said(&voices, me, Some(late));
    assert_eq!(voices.here(), Some(room));
    assert!(!voices.seat_unwanted(), "leaving would end the new one");
    assert_eq!(said(&voices, me, Some(room)), Seat::AsSaid);
    assert_eq!(voices.here(), Some(room));
    assert!(!voices.seat_unwanted());
    assert!(!voices.choice().self_mute);
}

/// Someone moves you, later, into a room you once couldn't join: that isn't the late seat.
#[test]
fn a_move_into_a_room_you_couldnt_join_before_counts() {
    let (me, other, room) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    couldnt_join(&voices, other);
    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
    said(&voices, me, Some(room));
    voices.moved(UserId::new(), room, other);
    assert_eq!(said(&voices, me, Some(other)), Seat::AsSaid);
    assert_eq!(voices.here(), Some(other));
    assert!(!voices.choice().self_mute, "it opens once you've been told");
}

/// In one room, you couldn't join another, and the word on the first comes behind that.
#[test]
fn a_late_seat_is_muted_whatever_was_said_of_the_room_youre_in() {
    let (me, room, late) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
    couldnt_join(&voices, late);
    said(&voices, me, Some(room));
    assert!(!voices.choice().self_mute);
    assert_eq!(said(&voices, me, Some(late)), Seat::AsSaid);
    assert_eq!(voices.here(), Some(late));
    assert!(voices.choice().self_mute);
}

/// You couldn't join, and sat down there with your phone: from here you still see it, and
/// can mute it, whether or not this device got a seat first.
#[test]
fn a_seat_on_your_other_device_is_heard_after_a_failed_join() {
    for late_first in [false, true] {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        up(&voices, me);
        couldnt_join(&voices, room);
        if late_first {
            voices.joined(me, seat(me, room, false, false));
            said(&voices, me, Some(room));
        }
        voices.joined(me, seat(me, room, false, false));
        said(&voices, me, None);
        assert_eq!(voices.here(), None);
        let muted = |c| VoiceChoice {
            self_mute: true,
            ..c
        };
        assert!(voices.choose(me, muted), "told the server: {late_first}");
        assert!(voices.next_tell().is_some_and(|t| t.sent.self_mute));
    }
}

/// The connection is lost before the seat is given back: your phone may have it since, so
/// that waits for what the next connection says.
#[test]
fn a_seat_is_given_back_only_on_this_connections_word() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    couldnt_join(&voices, room);
    said(&voices, me, Some(room));
    assert!(voices.seat_unwanted());
    voices.forget();
    assert!(!voices.seat_unwanted());
    voices.connected();
    voices.replace(me, vec![seat(me, room, false, false)]);
    assert!(!voices.seat_unwanted(), "whose, it hasn't said");
    said(&voices, me, Some(room));
    assert!(voices.seat_unwanted());
    assert_eq!(voices.here(), None);
}

/// After a crash in one room, a join of another pressed before the server's first word,
/// which fails: the seat from before opens nothing.
#[test]
fn a_seat_from_before_opens_nothing_after_a_failed_join() {
    let (me, before, room) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    couldnt_join(&voices, room);
    online(&voices, me, seat(me, before, false, false), true);
    assert_eq!(voices.here(), None);
    assert!(voices.seat_unwanted());
}

/// Nor while that join is on its way, which then counts.
#[test]
fn a_seat_from_before_opens_nothing_while_joining() {
    let (me, before, room) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    voices.connected();
    let ticket = voices.begin_join(room);
    voices.replace(me, vec![seat(me, before, false, false)]);
    said(&voices, me, Some(before));
    assert_eq!(voices.here(), None);
    voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
    assert_eq!(voices.here(), Some(room));
    assert!(!voices.seat_unwanted());
    said(&voices, me, Some(room));
    assert_eq!(voices.here(), Some(room));
    assert!(!voices.choice().self_mute);
}

/// Someone moved the seat you were given without an answer before you heard of it.
#[test]
fn a_late_seat_moved_elsewhere_opens_nothing() {
    let (me, room, other) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    couldnt_join(&voices, room);
    voices.forget();
    online(&voices, me, seat(me, other, false, false), true);
    assert_eq!(voices.here(), None);
    assert!(voices.seat_unwanted());
}

/// The request itself is late: you've been elsewhere since, and left.
#[test]
fn a_seat_that_comes_after_you_were_elsewhere_opens_nothing() {
    let (me, late, room) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    couldnt_join(&voices, late);
    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
    said(&voices, me, Some(room));
    voices.leave_here(me);
    said(&voices, me, None);
    voices.joined(me, seat(me, late, false, false));
    said(&voices, me, Some(late));
    assert_eq!(voices.here(), None);
    assert!(voices.seat_unwanted());
}

/// Two copies of the app have one seat: the one that didn't join leaves the other's alone,
/// and opens nothing itself.
#[test]
fn a_seat_the_other_copy_joined_is_left_to_it() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    voices.joined(me, seat(me, room, false, false));
    said(&voices, me, Some(room));
    assert_eq!(voices.here(), None);
    assert!(!voices.seat_unwanted());
}

/// You go on with a call on your phone: the seat is still yours, and muting it from here
/// reaches the server.
#[test]
fn a_seat_your_other_device_took_over_can_be_muted_from_here() {
    let muted = |c| VoiceChoice {
        self_mute: true,
        ..c
    };
    for asleep in [false, true] {
        let (me, room) = (UserId::new(), ChannelId::new());
        let voices = Voices::default();
        up(&voices, me);
        let ticket = voices.begin_join(room);
        let mine = seat(me, room, false, false);
        voices.joined_room(me, room, vec![mine], None, ticket);
        said(&voices, me, Some(room));
        if asleep {
            voices.forget();
            online(&voices, me, mine, false);
        } else {
            voices.joined(me, mine);
            said(&voices, me, None);
        }
        assert_eq!(voices.here(), None);
        assert!(voices.choose(me, muted), "told the server: asleep {asleep}");
    }
}

/// Joining again while the late seat there is being given back: the new seat's word comes
/// before the answer. A move after that is followed.
#[test]
fn a_move_after_joining_again_is_followed() {
    let (me, room, other) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    up(&voices, me);
    couldnt_join(&voices, room);
    said(&voices, me, Some(room));
    let ticket = voices.begin_join(room);
    let mine = seat(me, room, false, false);
    voices.joined(me, mine);
    said(&voices, me, Some(room));
    voices.joined_room(me, room, vec![mine], None, ticket);
    assert_eq!(voices.here(), Some(room));
    voices.moved(UserId::new(), room, other);
    said(&voices, me, Some(other));
    assert_eq!(voices.here(), Some(other));
}

/// The late seat's word comes while you're on your way to another room: your microphone
/// stays closed in between, and is as you had it where you asked to be. Not getting there,
/// you're muted where you are.
#[test]
fn a_late_seat_on_the_way_elsewhere_doesnt_mute_you_there() {
    for answered_first in [false, true] {
        for gets_there in [false, true] {
            let (me, home) = (UserId::new(), ChannelId::new());
            let (late, room) = (ChannelId::new(), ChannelId::new());
            let voices = Voices::default();
            up(&voices, me);
            let ticket = voices.begin_join(home);
            voices.joined(me, seat(me, home, false, false));
            said(&voices, me, Some(home));
            let answer = vec![seat(me, home, false, false)];
            voices.joined_room(me, home, answer, None, ticket);
            couldnt_join(&voices, late);
            let ticket = voices.begin_join(room);
            voices.joined(me, seat(me, late, false, false));
            said(&voices, me, Some(late));
            assert_eq!(voices.here(), Some(late));
            assert!(voices.arriving(), "closed on the way");
            let answer = vec![seat(me, room, false, false)];
            match (gets_there, answered_first) {
                (true, true) => voices.joined_room(me, room, answer, None, ticket),
                (true, false) => {
                    voices.joined(me, answer[0]);
                    said(&voices, me, Some(room));
                    voices.joined_room(me, room, answer, None, ticket);
                }
                (false, true) => assert!(voices.join_ended(room, &ticket)),
                // Answered, but the server says you're still where you were.
                (false, false) => {
                    voices.joined_room(me, room, answer, None, ticket);
                    said(&voices, me, Some(late));
                }
            }
            if gets_there && answered_first {
                assert!(voices.arriving(), "until its seat's word");
                voices.joined(me, seat(me, room, false, false));
                said(&voices, me, Some(room));
            }
            let there = if gets_there { room } else { late };
            assert_eq!(voices.here(), Some(there));
            assert!(!voices.arriving());
            assert_eq!(voices.choice().self_mute, !gets_there, "{answered_first}");
        }
    }
}
