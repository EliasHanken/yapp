//! A restart as the voice state sees it: whether the seat is asked back, and what the
//! server's words mean until it answers.

use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use super::*;
use crate::voice::VoiceChoice;
use crate::voice_host::HeldBack;

struct Night {
    voices: Voices,
    me: UserId,
    room: ChannelId,
}

fn seat(user: UserId, channel: ChannelId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: channel,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

impl Night {
    /// You, in a room on this device, with run "one" of the server.
    fn before() -> Night {
        let night = Night {
            voices: Voices::default(),
            me: UserId::new(),
            room: ChannelId::new(),
        };
        night.voices.connected();
        assert_eq!(night.named("one"), AfterReady::AsBefore);
        night.snapshot(true, true);
        night
    }

    /// `ready` from `run`, with the call up.
    fn named(&self, run: &str) -> AfterReady {
        let up = Some(self.room);
        self.voices.server_run(Some(run), up, Instant::now())
    }

    /// The connection drops, and is back, to `run`.
    fn back_to(&self, run: &str) -> AfterReady {
        self.voices.forget();
        self.voices.connected();
        self.named(run)
    }

    /// The gateway says where your seat is, if it's on this device.
    fn said(&self, here: Option<ChannelId>) {
        self.voices.said(self.me, here);
    }

    /// The seats a new connection brings: whether you have one, and whether it's here.
    fn snapshot(&self, seated: bool, here: bool) {
        let mine = seated.then(|| seat(self.me, self.room));
        self.voices.replace(self.me, mine.into_iter().collect());
        self.voices.set_here(here.then_some(self.room));
    }

    fn ask(&self) -> Option<JoinTicket> {
        match (self.voices).begin_reclaim(self.room, self.voices.connection()) {
            Ask::Now(ticket) => Some(ticket),
            Ask::SeatsFirst | Ask::NotNow => None,
        }
    }
}

#[test]
fn only_a_restart_loses_the_seat() {
    let night = Night::before();
    assert_eq!(night.back_to("one"), AfterReady::AsBefore, "a blip");
    night.snapshot(true, true);
    assert_eq!(night.back_to("two"), AfterReady::AskBack(night.room));
}

#[test]
fn until_the_server_answers_you_are_still_in_the_call() {
    let night = Night::before();
    night.back_to("two");
    night.snapshot(false, false);
    assert_eq!(night.voices.here(), Some(night.room));
    assert!(!night.voices.seats_known(), "yours is missing");
    let ticket = night.ask().expect("still wanted");
    let seats = vec![seat(night.me, night.room)];
    (night.voices).joined_room(night.me, night.room, seats, None, ticket);
    assert!(night.voices.seats_known());
    assert_eq!(
        night.voices.choice(),
        VoiceChoice::default(),
        "as open as before"
    );
    assert!(night.ask().is_none(), "once");
}

#[test]
fn a_connection_lost_while_asking_asks_again_on_the_next() {
    let night = Night::before();
    night.back_to("two");
    let first = night.voices.connection();
    assert_eq!(night.back_to("two"), AfterReady::AskBack(night.room));
    night.snapshot(false, false);
    let before = night.voices.begin_reclaim(night.room, first);
    assert!(matches!(before, Ask::NotNow), "{before:?}");
    assert!(night.ask().is_some());
}

#[test]
fn a_call_that_stopped_isnt_asked_back() {
    let night = Night::before();
    night.voices.forget();
    night.voices.connected();
    let after = (night.voices).server_run(Some("two"), None, Instant::now());
    assert_eq!(after, AfterReady::Over(night.room));
    assert_eq!(night.voices.here(), None);
}

/// The call stops while the server is asked, and the seat comes after: it opens nothing.
#[test]
fn a_seat_given_back_too_late_opens_nothing() {
    let night = Night::before();
    night.back_to("two");
    night.snapshot(false, false);
    let ticket = night.ask().unwrap();
    assert_eq!(night.voices.not_reclaimed(), Some(night.room));
    night.said(Some(night.room));
    assert_eq!(night.voices.here(), None);
    let seats = vec![seat(night.me, night.room)];
    (night.voices).joined_room(night.me, night.room, seats, None, ticket);
    assert_eq!(night.voices.here(), None);
    assert!(night.voices.seat_unwanted(), "so it's given up");
}

/// Two requests may still be answered after you left, each with a seat of its own: neither
/// opens anything. Joining again is a press.
#[test]
fn a_seat_that_comes_again_after_you_left_opens_nothing() {
    for back_first in [false, true] {
        let night = Night::before();
        night.back_to("two");
        night.snapshot(false, false);
        let given_up = night.ask().unwrap();
        assert!(night.voices.join_ended(night.room, &given_up));
        let ticket = night.ask().unwrap();
        if back_first {
            let seats = vec![seat(night.me, night.room)];
            (night.voices).joined_room(night.me, night.room, seats, None, ticket);
            night.said(Some(night.room));
        }
        night.voices.leave_here(night.me);
        if back_first {
            night.said(None);
        }
        for time in 1..=2 {
            night.said(Some(night.room));
            assert_eq!(night.voices.here(), None, "time {time}, {back_first}");
            assert!(night.voices.seat_unwanted(), "so it's given up");
            night.said(None);
        }
        night.voices.begin_join(night.room);
        night.said(Some(night.room));
        assert_eq!(night.voices.here(), Some(night.room), "a press");
    }
}

/// The call stopped before the seats came: there's nothing to ask for any more, and they
/// tell whether you went on with another device.
#[test]
fn the_seats_tell_where_a_stopped_call_went() {
    for elsewhere in [true, false] {
        let night = Night::before();
        night.voices.forget();
        night.voices.connected();
        (night.voices).server_run(Some("two"), None, Instant::now());
        let connection = night.voices.connection();
        assert_eq!(night.voices.seat_on(connection), None, "not known yet");
        night.snapshot(elsewhere, false);
        let there = elsewhere.then_some(night.room);
        assert_eq!(night.voices.seat_on(connection), Some(there));
        assert_eq!(night.voices.here(), None);
    }
}

#[test]
fn a_seat_on_another_device_is_where_you_are() {
    let night = Night::before();
    night.back_to("two");
    let early = (night.voices).begin_reclaim(night.room, night.voices.connection());
    assert!(matches!(early, Ask::SeatsFirst), "{early:?}");
    night.snapshot(true, false);
    assert_eq!(night.voices.here(), None);
    assert!(night.ask().is_none());
    assert_eq!(night.voices.not_reclaimed(), None, "nothing was lost");
    // And after the snapshot: he joins with the other one while this one asks.
    let night = Night::before();
    night.back_to("two");
    night.snapshot(false, false);
    night.voices.set_here(None);
    assert_eq!(night.voices.here(), None);
    assert!(night.ask().is_none());
}

#[test]
fn going_quieter_while_asking_counts_and_louder_waits() {
    let night = Night::before();
    night.back_to("two");
    night.snapshot(false, false);
    let mute = |self_mute| move |c| VoiceChoice { self_mute, ..c };
    assert!(
        !night.voices.choose(night.me, mute(true)),
        "nobody to tell yet"
    );
    assert!(night.voices.choice().self_mute && !night.voices.to_tell());
    let ticket = night.ask().unwrap();
    assert!(ticket.telling.sent.self_mute, "asked back muted");
}

/// An older server names no run, and forgot the seat: the app is out, as it always was.
#[test]
fn a_server_that_names_no_run_is_asked_for_nothing() {
    let night = Night::before();
    night.voices.forget();
    night.voices.connected();
    let after = (night.voices).server_run(None, Some(night.room), Instant::now());
    assert_eq!(after, AfterReady::AsBefore);
    night.snapshot(false, false);
    assert_eq!(night.voices.here(), None);
    assert!(night.ask().is_none());
}

/// The server says it again as you get your seat. Until then nothing it kept out goes in.
#[test]
fn what_held_you_back_holds_until_you_are_back_in_your_seat() {
    let why = HeldBack {
        by: yapp_protocol::voice_host::HeldBackBy::Mute,
        until: None,
    };
    let night = Night::before();
    night.voices.set_held_back(night.room, Some(why));
    night.back_to("two");
    night.back_to("two");
    assert_eq!(night.voices.held_back(), Some(why), "asking, twice");
    night.snapshot(false, false);
    let ticket = night.ask().unwrap();
    let seats = vec![seat(night.me, night.room)];
    (night.voices).joined_room(night.me, night.room, seats, None, ticket);
    assert_eq!(night.voices.held_back(), Some(why), "not said yet");
    night.voices.set_held_back(night.room, None);
    assert_eq!(night.voices.held_back(), None, "said: it's over");

    night.voices.set_held_back(night.room, Some(why));
    assert_eq!(night.back_to("two"), AfterReady::AsBefore);
    assert_eq!(night.voices.held_back(), None, "no restart: as ever");
}

/// The connection drops again before the server has said anything on it, and then it restarts:
/// what it said last still holds.
#[test]
fn what_held_you_back_outlasts_a_connection_that_said_nothing() {
    let why = HeldBack {
        by: yapp_protocol::voice_host::HeldBackBy::Mute,
        until: None,
    };
    let night = Night::before();
    night.voices.set_held_back(night.room, Some(why));
    assert_eq!(night.back_to("one"), AfterReady::AsBefore);
    assert_eq!(night.back_to("two"), AfterReady::AskBack(night.room));
    assert_eq!(night.voices.held_back(), Some(why));

    // One that brought the seats said all there was: nothing holds you back any more.
    let night = Night::before();
    night.voices.set_held_back(night.room, Some(why));
    night.back_to("one");
    night.snapshot(true, true);
    assert_eq!(night.back_to("two"), AfterReady::AskBack(night.room));
    assert_eq!(night.voices.held_back(), None);
}

/// The mute ends while the server restarts, and the answer that gives the seat back is lost with
/// its connection. The next one has the seat and says of nothing that holds you back: nothing
/// does. It unmutes nothing by itself.
#[test]
fn what_held_you_back_is_over_once_your_seat_comes_without_it() {
    let why = HeldBack {
        by: yapp_protocol::voice_host::HeldBackBy::Mute,
        until: None,
    };
    let asking = || {
        let night = Night::before();
        night.voices.set_held_back(night.room, Some(why));
        night.back_to("two");
        night.snapshot(false, false);
        let lost = night.ask().unwrap();
        assert_eq!(night.back_to("two"), AfterReady::AskBack(night.room));
        night.voices.join_ended(night.room, &lost);
        assert_eq!(night.voices.held_back(), Some(why), "the seats aren't here");
        night
    };
    let night = asking();
    let mut mine = seat(night.me, night.room);
    mine.self_mute = true;
    night.voices.replace(night.me, vec![mine]);
    night.voices.set_here(Some(night.room));
    assert_eq!(night.voices.held_back(), None);
    assert!(night.voices.choice().self_mute, "it takes a press");

    // Said on this connection, before the seats, it still holds.
    let night = asking();
    night.voices.set_held_back(night.room, Some(why));
    night.snapshot(true, true);
    assert_eq!(night.voices.held_back(), Some(why));

    // The seat comes only after the seats did: the server says next what holds you back.
    let night = asking();
    night.snapshot(false, false);
    night.said(Some(night.room));
    assert_eq!(night.voices.held_back(), Some(why));
}

/// The others are waited for in the call they were in, and nowhere else.
#[test]
fn the_others_are_waited_for_only_where_they_were() {
    let coming = |n: &Night| n.voices.others_coming_back(Instant::now());
    let back = || {
        let night = Night::before();
        night.back_to("two");
        night.snapshot(false, false);
        let ticket = night.ask().unwrap();
        let seats = vec![seat(night.me, night.room)];
        (night.voices).joined_room(night.me, night.room, seats, None, ticket);
        night.voices.set_here(Some(night.room));
        assert!(coming(&night), "still the same room");
        night
    };
    let night = back();
    night.voices.leave_here(night.me);
    assert!(!coming(&night), "left");
    let night = back();
    night.voices.set_here(Some(ChannelId::new()));
    assert!(!coming(&night), "moved");
    let night = back();
    let other = ChannelId::new();
    let ticket = night.voices.begin_join(other);
    (night.voices).joined_room(night.me, other, vec![seat(night.me, other)], None, ticket);
    assert!(!coming(&night), "joined another");
}

/// Whoever watches through a restart says so once they're back. Until they had the time, that
/// nobody is named says nothing, in whatever call and however you came there.
#[test]
fn who_watches_isnt_known_until_everyone_had_time_to_come_back() {
    let start = Instant::now();
    let after = |secs| start + Duration::from_secs(secs);
    let back_in = |n: &Night, secs| n.voices.watchers_back_in(after(secs));
    let ready = |n: &Night, run, secs| {
        n.voices.forget();
        n.voices.connected();
        n.voices.server_run(Some(run), None, after(secs));
    };
    let new = || Night {
        voices: Voices::default(),
        me: UserId::new(),
        room: ChannelId::new(),
    };

    // An app started just now can't tell how long the server has been up.
    let night = new();
    assert_eq!(back_in(&night, 0), None, "nothing was heard yet");
    ready(&night, "one", 0);
    assert!(back_in(&night, 0).is_some());
    let moment = OTHERS_BACK_WITHIN.as_secs();
    assert!(back_in(&night, moment + 1).is_some(), "time to say it");
    assert_eq!(back_in(&night, 30), None);

    // A break changes nothing; a restart does, and joining a call then doesn't end it.
    ready(&night, "one", 40);
    assert_eq!(back_in(&night, 40), None);
    ready(&night, "two", 60);
    night.snapshot(true, true);
    night.voices.set_here(Some(ChannelId::new()));
    assert!(back_in(&night, 61).is_some());
    ready(&night, "two", 70);
    assert!(
        back_in(&night, 71).is_some(),
        "from when it was first heard of"
    );
    assert_eq!(back_in(&night, 86), None);
}

/// A seat that comes after you left (you pressed twice, even) opens nothing.
#[test]
fn a_seat_that_comes_after_leaving_twice_opens_nothing() {
    let night = Night::before();
    night.voices.leave_here(night.me);
    night.voices.leave_here(night.me);
    night.voices.set_here(Some(night.room));
    assert_eq!(night.voices.here(), None);
}
