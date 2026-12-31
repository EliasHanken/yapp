//! Being moved, as the voice state sees it: when the microphone may open, and each way
//! out of the pause before it does.

use std::time::Instant;

use yapp_protocol::http::VoiceStateDto;

use super::*;
use crate::voice::{Joining, mic_open};
use crate::voice_host::HeldBack;

const MUTED: VoiceChoice = VoiceChoice {
    self_mute: true,
    self_deaf: false,
};

struct Moved {
    voices: Voices,
    me: UserId,
    by: UserId,
    lounge: ChannelId,
    studio: ChannelId,
}

fn seat(user: UserId, channel: ChannelId, mute: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: channel,
        self_mute: mute,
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

impl Moved {
    /// You, in the lounge on this device with an open microphone.
    fn before() -> Moved {
        let moved = Moved {
            voices: Voices::default(),
            me: UserId::new(),
            by: UserId::new(),
            lounge: ChannelId::new(),
            studio: ChannelId::new(),
        };
        moved.voices.connected();
        moved.back_in(moved.lounge);
        moved
    }

    /// The server's snapshot: you're in `room`, unmuted.
    fn back_in(&self, room: ChannelId) {
        self.voices
            .replace(self.me, vec![seat(self.me, room, false)]);
        self.voices.set_here(Some(room));
    }

    /// The frames of a move, in the order they come.
    fn moves(&self, from: ChannelId, to: ChannelId) {
        self.voices.moved(self.by, from, to);
        self.seat_moves(from, to);
    }

    /// The same without the word on who did it.
    fn seat_moves(&self, from: ChannelId, to: ChannelId) {
        self.voices.left_channel(self.me, from);
        let muted = self.voices.choice().self_mute;
        self.voices.joined(self.me, seat(self.me, to, muted));
        self.voices.set_here(Some(to));
    }

    /// You, just moved from the lounge to the studio.
    fn to_the_studio() -> Moved {
        let moved = Moved::before();
        moved.moves(moved.lounge, moved.studio);
        moved
    }

    /// The app says the move now to say. Returns it.
    fn say(&self) -> MovedYou {
        let moved = self.voices.moved_to_say().expect("a move to say");
        assert!(self.voices.moved_said(moved), "and to wait for");
        moved
    }

    fn sends(&self) -> bool {
        self.sends_with(VoiceInput::Open)
    }

    fn sends_with(&self, input: VoiceInput) -> bool {
        let v = &self.voices;
        let here = v.here().is_some() && !v.arriving();
        mic_open(here, v.choice(), input, v.talking())
    }
}

#[test]
fn an_open_microphone_waits_until_the_move_is_said_and_the_pause_is_over() {
    let m = Moved::before();
    assert!(m.sends());
    m.voices.moved(m.by, m.lounge, m.studio);
    assert!(!m.sends(), "from the first word of it");
    assert_eq!(m.voices.moved_to_say(), None, "not there yet");
    m.seat_moves(m.lounge, m.studio);
    assert!(!m.sends());

    let moved = m.say();
    assert_eq!((moved.by, moved.from, moved.to), (m.by, m.lounge, m.studio));
    assert!(!m.sends(), "said, only just");
    assert_eq!(m.voices.moved_to_say(), None, "once");
    m.voices.pause_over(moved);
    assert!(m.sends());
    assert_eq!(m.voices.moved_you(), Some(moved), "the way back stays");
}

#[test]
fn a_move_nobody_was_told_of_never_opens_a_microphone() {
    let m = Moved::to_the_studio();
    let moved = m.voices.moved_you().unwrap();
    m.voices.pause_over(moved);
    assert!(!m.sends());
    // Not even by hand.
    m.voices.choose(m.me, |_| MUTED);
    m.voices.choose(m.me, |_| VoiceChoice::default());
    m.voices.set_talking(true);
    assert!(!m.sends() && !m.sends_with(VoiceInput::PushToTalk));
}

#[test]
fn a_moved_seat_opens_no_muted_microphone() {
    let m = Moved::before();
    m.voices.choose(m.me, |_| MUTED);
    m.moves(m.lounge, m.studio);
    let moved = m.say();
    m.voices.pause_over(moved);
    assert!(!m.sends());
    assert_eq!(m.voices.choice(), MUTED);
}

#[test]
fn muting_during_the_pause_holds_after_it() {
    let m = Moved::to_the_studio();
    let moved = m.say();
    m.voices.choose(m.me, |_| MUTED);
    m.voices.pause_over(moved);
    assert!(!m.sends());
}

#[test]
fn a_held_push_to_talk_key_is_let_go_and_a_press_waits_for_the_pause() {
    let m = Moved::before();
    m.voices.set_talking(true);
    m.moves(m.lounge, m.studio);
    let moved = m.say();
    m.voices.set_talking(true);
    assert!(!m.sends_with(VoiceInput::PushToTalk), "pressed too soon");
    m.voices.set_talking(false);
    m.voices.pause_over(moved);
    assert!(!m.sends_with(VoiceInput::PushToTalk), "and let go since");
    m.voices.set_talking(true);
    assert!(m.sends_with(VoiceInput::PushToTalk));
}

#[test]
fn leaving_during_the_pause_ends_it() {
    let m = Moved::to_the_studio();
    let moved = m.say();
    m.voices.leave_here(m.me);
    m.voices.pause_over(moved);
    assert!(!m.sends());
    assert_eq!(m.voices.moved_you(), None);
}

#[test]
fn a_move_that_crosses_your_leaving_doesnt_bring_you_back() {
    let m = Moved::before();
    m.voices.leave_here(m.me);
    m.moves(m.lounge, m.studio);
    assert_eq!(m.voices.here(), None);
    assert_eq!(m.voices.moved_to_say(), None);
}

#[test]
fn a_second_move_starts_over() {
    let m = Moved::to_the_studio();
    let first = m.say();
    m.moves(m.studio, m.lounge);
    m.voices.pause_over(first);
    assert!(!m.sends(), "the first one's pause isn't the second's");
    let second = m.say();
    assert_eq!((second.from, second.to), (m.studio, m.lounge));
    m.voices.pause_over(first);
    assert!(!m.sends());
    m.voices.pause_over(second);
    assert!(m.sends());
}

/// The same move twice in a row is two moves.
#[test]
fn the_same_move_again_starts_over() {
    let m = Moved::to_the_studio();
    let first = m.say();
    m.moves(m.studio, m.lounge);
    m.moves(m.lounge, m.studio);
    m.voices.pause_over(first);
    assert!(!m.sends());
    assert!(!m.voices.moved_said(first), "that one is over");
    assert_ne!(m.say(), first);
}

#[test]
fn what_cuts_the_pause_short_leaves_opening_to_a_press() {
    let m = Moved::to_the_studio();
    let moved = m.say();
    assert!(m.voices.cut_short());
    m.voices.choose(m.me, |_| MUTED);
    m.voices.pause_over(moved);
    assert!(!m.sends());
    assert!(!m.voices.cut_short(), "nothing waits any more");
    m.voices.choose(m.me, |_| VoiceChoice::default());
    let telling = m.voices.next_tell().unwrap();
    m.voices.answered(&telling);
    m.voices.joined(m.me, seat(m.me, m.studio, false));
    assert!(m.sends());
    assert!(!m.voices.cut_short(), "nor once it's open");
}

#[test]
fn cut_short_before_it_was_said_it_is_still_to_say() {
    let m = Moved::to_the_studio();
    assert!(m.voices.cut_short());
    assert!(!m.sends());
    let moved = m.voices.moved_to_say().unwrap();
    assert!(!m.voices.moved_said(moved), "with nothing to wait for");
    assert_eq!(m.voices.moved_to_say(), None);
}

/// Going back during the pause: the pause ends while the join is on its way, and the
/// microphone opens where you go, not where you were put.
#[test]
fn going_back_during_the_pause_opens_nothing_on_the_way() {
    let m = Moved::to_the_studio();
    let moved = m.say();
    let ticket = m.voices.begin_join(m.lounge);
    m.voices.pause_over(moved);
    assert!(!m.sends(), "still in the studio");
    let states = vec![seat(m.me, m.lounge, false)];
    m.voices.joined_room(m.me, m.lounge, states, None, ticket);
    assert!(m.sends(), "back, by your own hand");
    assert_eq!(m.voices.moved_you(), None);
}

/// A client with nothing to talk to, whose every request fails, just moved from the
/// lounge to the studio.
async fn moved_client(dir: &tempfile::TempDir) -> (ClientHandle, Moved) {
    let client = ClientHandle::open_offline(&dir.path().join("cache.db"), UserId::new())
        .await
        .unwrap();
    let m = Moved {
        me: client.user_id(),
        by: UserId::new(),
        lounge: ChannelId::new(),
        studio: ChannelId::new(),
        voices: Voices::default(),
    };
    let voice = &client.shared.voice;
    voice.set_here(Some(m.lounge));
    voice.moved(m.by, m.lounge, m.studio);
    voice.joined(m.me, seat(m.me, m.studio, false));
    voice.set_here(Some(m.studio));
    (client, m)
}

/// Whether the way back fails before the pause ends or after it.
#[tokio::test]
async fn going_back_that_fails_leaves_you_muted_until_you_press() {
    let dir = tempfile::tempdir().unwrap();
    let (client, m) = moved_client(&dir).await;
    let moved = client.moved_to_say().unwrap();
    let saying = tokio::spawn({
        let client = client.clone();
        async move { client.moved_said(moved).await }
    });
    tokio::task::yield_now().await;
    client.join_voice(m.lounge).await.unwrap_err();
    saying.await.unwrap();
    assert!(!client.mic_open());
    assert_eq!(client.voice_choice(), MUTED);
    assert_eq!(client.moved_you(), Some(moved), "the way back stays");
}

#[tokio::test]
async fn going_back_that_fails_after_the_pause_leaves_you_muted_too() {
    let dir = tempfile::tempdir().unwrap();
    let (client, m) = moved_client(&dir).await;
    let voice = &client.shared.voice;
    let moved = client.moved_to_say().unwrap();
    assert!(voice.moved_said(moved));
    let joining = Joining::start(&client.shared, m.lounge, false);
    voice.pause_over(moved);
    drop(joining);
    assert_eq!(client.voice_choice(), MUTED);
    // It may be long ago by now: said again, which opens nothing.
    assert_eq!(client.moved_to_say(), Some(moved));
    client.moved_said(moved).await;
    assert!(!client.mic_open());
}

/// A seat that goes to another room without a word on who moved it, and that this device
/// didn't ask for, is one nobody can be told of.
#[test]
fn a_room_you_were_put_in_without_a_word_you_enter_muted() {
    let m = Moved::before();
    m.seat_moves(m.lounge, m.studio);
    assert!(!m.sends());
    assert_eq!(m.voices.choice(), MUTED);
    assert!(m.voices.to_tell(), "others see it");
}

#[test]
fn a_room_you_joined_yourself_you_enter_as_you_were() {
    let m = Moved::before();
    let ticket = m.voices.begin_join(m.studio);
    // The gateway can be ahead of the answer, or the answer be lost.
    m.seat_moves(m.lounge, m.studio);
    assert!(m.sends());
    m.voices.join_ended(m.studio, &ticket);
    m.voices.set_here(Some(m.studio));
    assert!(m.sends());
}

#[test]
fn why_you_cant_speak_goes_with_the_room_and_the_connection() {
    let why = HeldBack {
        by: yapp_protocol::voice_host::HeldBackBy::Mute,
        until: None,
    };
    let m = Moved::before();
    m.voices.set_held_back(m.studio, Some(why));
    assert_eq!(m.voices.held_back(), None, "said of a room you're not in");
    m.voices.set_held_back(m.lounge, Some(why));
    assert_eq!(m.voices.held_back(), Some(why));
    m.moves(m.lounge, m.studio);
    assert_eq!(m.voices.held_back(), None);

    m.voices.set_held_back(m.studio, Some(why));
    m.voices.forget();
    assert_eq!(m.voices.held_back(), Some(why), "until the server says");
    m.voices.connected();
    assert_eq!(m.voices.held_back(), None);
    m.voices.set_held_back(m.studio, Some(why));
    m.voices.set_held_back(m.studio, None);
    assert_eq!(m.voices.held_back(), None);
}

/// Undeafening shows the mute that stays, on every way into being held back.
#[test]
fn while_held_back_you_are_muted_and_want_to_be() {
    let why = HeldBack {
        by: yapp_protocol::voice_host::HeldBackBy::Mute,
        until: None,
    };
    let deaf = |c| VoiceChoice {
        self_deaf: true,
        ..c
    };
    let hears = |c| VoiceChoice {
        self_deaf: false,
        ..c
    };
    let undeafens = |m: &Moved| {
        assert!(m.voices.choose(m.me, hears));
        let telling = m.voices.next_tell().unwrap();
        assert_eq!(telling.sent, MUTED, "what the server will show");
        m.voices.answered(&telling);
        m.voices.joined(m.me, seat(m.me, m.lounge, true));
        m.voices
            .expire(Instant::now() + crate::voice::ECHO_WITHIN * 2);
        assert_eq!(m.voices.louder_not_told(), None);
        assert_eq!(m.voices.choice(), MUTED);
    };
    let deafened = || {
        let m = Moved::before();
        m.voices.choose(m.me, deaf);
        let telling = m.voices.next_tell().unwrap();
        m.voices.answered(&telling);
        let shown = VoiceStateDto {
            self_deaf: true,
            ..seat(m.me, m.lounge, true)
        };
        m.voices.joined(m.me, shown);
        m
    };

    // Muted by someone while deafened, or deafened since.
    let m = deafened();
    m.voices.set_held_back(m.lounge, Some(why));
    undeafens(&m);

    // Unmuting changes nothing until it's lifted, and then it takes a press.
    m.voices.choose(m.me, |_| VoiceChoice::default());
    assert_eq!(m.voices.next_tell().map(|t| t.sent), Some(MUTED));
    m.voices.set_held_back(m.lounge, None);
    assert_eq!(m.voices.choice(), MUTED);
    m.voices.choose(m.me, |_| VoiceChoice::default());
    let telling = m.voices.next_tell().unwrap();
    assert_eq!(telling.sent, VoiceChoice::default());
}

/// The word on it can come before the seat it's about does.
#[test]
fn a_room_that_holds_you_back_you_enter_wanting_to_be_muted() {
    let why = HeldBack {
        by: yapp_protocol::voice_host::HeldBackBy::Lockdown,
        until: None,
    };
    let m = Moved::before();
    let ticket = m.voices.begin_join(m.studio);
    m.voices.set_held_back(m.studio, Some(why));
    let states = vec![seat(m.me, m.studio, true)];
    m.voices.joined_room(m.me, m.studio, states, None, ticket);
    m.voices
        .expire(Instant::now() + crate::voice::ECHO_WITHIN * 2);
    assert_eq!(m.voices.louder_not_told(), None);
    assert_eq!(m.voices.choice(), MUTED);
}
