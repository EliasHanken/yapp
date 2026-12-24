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
    }
}

/// The gateway is up and says where everyone sits, and whether your seat is `here`.
fn online(voices: &Voices, me: UserId, seat: VoiceStateDto, here: bool) -> Seat {
    voices.connected();
    voices.replace(me, vec![seat]);
    said(voices, me, here.then_some(seat.channel_id))
}

/// As [`seat_said`], but for telling the server.
fn said(voices: &Voices, me: UserId, here: Option<ChannelId>) -> Seat {
    let whose = voices.whose_seat(me, here);
    voices.set_here(here.filter(|_| whose != Seat::NotOurs));
    whose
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
        assert!(voices.still_to_give_back(room));
        let wanted = VoiceChoice {
            self_mute: mute,
            self_deaf: deaf,
        };
        assert_eq!(voices.choice(), wanted);

        voices.set_here(None);
        assert!(!voices.still_to_give_back(room), "the server let go of it");
    }
}

#[test]
fn joining_before_its_given_back_keeps_the_new_seat() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    online(&voices, me, seat(me, room, false, false), true);
    let ticket = voices.begin_join(room);
    assert!(!voices.still_to_give_back(room));
    let mine = seat(me, room, false, false);
    voices.joined_room(me, room, vec![mine], None, ticket);
    assert!(!voices.still_to_give_back(room));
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
    assert!(voices.still_to_give_back(room));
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

/// The app gave up on joining `room`, on which the server never answered.
fn couldnt_join(voices: &Voices, room: ChannelId) {
    let ticket = voices.begin_join(room);
    assert!(voices.join_ended(room, &ticket));
}

#[test]
fn a_seat_from_a_join_given_up_on_is_given_back_each_time() {
    let (me, room) = (UserId::new(), ChannelId::new());
    let voices = Voices::default();
    voices.connected();
    couldnt_join(&voices, room);
    for _ in 0..2 {
        assert_eq!(said(&voices, me, Some(room)), Seat::Late(room));
        assert_eq!(voices.here(), None);
        assert!(voices.still_to_give_back(room));
        assert_eq!(said(&voices, me, None), Seat::AsSaid);
        assert!(!voices.still_to_give_back(room), "it's gone, or elsewhere");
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
    voices.connected();
    couldnt_join(&voices, late);
    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
    assert_eq!(said(&voices, me, Some(late)), Seat::Late(late));
    assert_eq!(voices.here(), Some(room));
    assert_eq!(said(&voices, me, Some(room)), Seat::AsSaid);
    assert_eq!(voices.here(), Some(room));
    assert!(!voices.still_to_give_back(late));
    assert!(!voices.choice().self_mute);
}

/// Someone moves you, later, into a room you once couldn't join: that isn't the late seat.
#[test]
fn a_move_into_a_room_you_couldnt_join_before_counts() {
    let (me, other, room) = (UserId::new(), ChannelId::new(), ChannelId::new());
    let voices = Voices::default();
    voices.connected();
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
    voices.connected();
    let ticket = voices.begin_join(room);
    voices.joined_room(me, room, vec![seat(me, room, false, false)], None, ticket);
    couldnt_join(&voices, late);
    said(&voices, me, Some(room));
    assert!(!voices.choice().self_mute);
    assert_eq!(said(&voices, me, Some(late)), Seat::AsSaid);
    assert_eq!(voices.here(), Some(late));
    assert!(voices.choice().self_mute);
}
