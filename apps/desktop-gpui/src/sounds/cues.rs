//! Which sound a change in the app calls for. Pure: the shell hands in what it sees
//! now ([`Moment`]) and gets back what to play ([`Cue`]); nothing here touches audio.
//!
//! The client says only "voice changed", so cues come from comparing one moment with
//! the last. The first moment is a baseline and plays nothing: opening the app in the
//! middle of a call isn't news. (A call ringing you still rings once the client hears
//! of it, which is after that first moment.)

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use yapp_client_core::VoiceChoice;
use yapp_domain::{ChannelId, UserId};

use super::Sound;
use super::ring::Ring;

/// What the app should do with its sounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Play(Sound),
    Ring(Ring),
    StopRing(Ring),
}

/// What the sounds depend on, at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moment {
    /// Conversations whose calls ring you.
    pub ringing: BTreeSet<ChannelId>,
    /// The call or voice room this device holds a seat in.
    pub seat: Option<Seat>,
    /// Someone moved you to that seat: a sound of its own says so
    /// ([`super::Sounds::moved`]).
    pub moved: bool,
    /// You left by yourself, alone in the call, with the window behind others: nobody is
    /// to look up for that.
    pub left_unseen: bool,
    /// Your mute and deafen choice.
    pub choice: VoiceChoice,
}

/// A seat this device holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seat {
    pub channel: ChannelId,
    /// How many others a conversation's call rings; 0 in a voice room, which rings
    /// nobody.
    pub rings: usize,
    /// Everyone else in it now; `None` while that isn't known (offline, or the
    /// reconnect's seat snapshot hasn't come yet).
    pub others: Option<BTreeSet<UserId>>,
    /// Who declined this call.
    pub declined: BTreeSet<UserId>,
}

/// The longest a call rings before the server gives up (apps/server `RING_TIMEOUT`).
pub const RING_TIMEOUT: Duration = Duration::from_secs(30);

/// After you join, others already there arrive in the same breath: no "someone
/// joined" for them, and no ringing back until you have been alone this long.
const SETTLE: Duration = Duration::from_millis(1500);

/// A burst (five people joining at once) plays one sound.
const BURST: Duration = Duration::from_millis(1200);

/// Turns moments into cues. Remembers the last moment, when you started ringing
/// someone, and when each sound last played.
#[derive(Debug, Default)]
pub struct Cues {
    last: Option<Moment>,
    /// When you joined your seat.
    seated_at: Option<Instant>,
    /// You started a call that nobody has answered yet.
    calling: Option<Calling>,
    played: HashMap<Sound, Instant>,
}

/// A call you started, from joining it alone.
#[derive(Debug, Clone, Copy)]
struct Calling {
    since: Instant,
    /// Ringing back (after [`SETTLE`]).
    ringing: bool,
}

impl Cues {
    /// What changed since the last moment calls for.
    pub fn observe(&mut self, now: Moment, at: Instant) -> Vec<Cue> {
        let Some(before) = self.last.replace(now.clone()) else {
            return Vec::new();
        };
        let mut cues = Vec::new();
        self.rings(&before, &now, &mut cues);
        self.seat(&before, &now, at, &mut cues);
        self.calling(&before, &now, at, &mut cues);
        if let (Some(a), Some(b)) = (&before.seat, &now.seat)
            && a.channel == b.channel
        {
            self.people(a, b, at, &mut cues);
            choice_cue(before.choice, now.choice, &mut cues);
        }
        cues
    }

    /// Time passing: a call you started rings back once you've been alone in it for
    /// [`SETTLE`], and stops when the server would give up ([`RING_TIMEOUT`]).
    pub fn tick(&mut self, at: Instant) -> Vec<Cue> {
        let Some(call) = &mut self.calling else {
            return Vec::new();
        };
        let waited = at.duration_since(call.since);
        if waited >= RING_TIMEOUT {
            self.calling = None;
            return vec![Cue::StopRing(Ring::Outgoing), Cue::Play(Sound::CallEnded)];
        }
        if !call.ringing && waited >= SETTLE {
            call.ringing = true;
            return vec![Cue::Ring(Ring::Outgoing)];
        }
        Vec::new()
    }

    /// When [`Cues::tick`] next has something to do, if ever.
    pub fn next_tick(&self) -> Option<Instant> {
        self.calling.map(|call| match call.ringing {
            false => call.since + SETTLE,
            true => call.since + RING_TIMEOUT,
        })
    }

    /// Whether your own call is ringing others now.
    #[cfg(test)]
    fn is_calling(&self) -> bool {
        self.calling.is_some_and(|c| c.ringing)
    }

    /// A mention or direct message arrived that deserves a sound (see
    /// [`message_deserves_sound`]); a burst of them plays once.
    pub fn message(&mut self, at: Instant) -> Vec<Cue> {
        self.debounced(Sound::Message, at).into_iter().collect()
    }

    fn rings(&mut self, before: &Moment, now: &Moment, cues: &mut Vec<Cue>) {
        match (before.ringing.is_empty(), now.ringing.is_empty()) {
            (true, false) => cues.push(Cue::Ring(Ring::Incoming)),
            (false, true) => cues.push(Cue::StopRing(Ring::Incoming)),
            _ => {}
        }
    }

    fn seat(&mut self, before: &Moment, now: &Moment, at: Instant, cues: &mut Vec<Cue>) {
        let was = before.seat.as_ref().map(|s| s.channel);
        let is = now.seat.as_ref().map(|s| s.channel);
        if was == is {
            return;
        }
        match is {
            Some(_) => {
                self.seated_at = Some(at);
                if !now.moved {
                    cues.push(Cue::Play(Sound::JoinSelf));
                }
            }
            None => {
                self.seated_at = None;
                if !now.left_unseen {
                    cues.push(Cue::Play(Sound::LeaveSelf));
                }
            }
        }
    }

    /// The caller's side of ringing: from starting a call until someone answers, all
    /// decline, you leave, or it times out.
    fn calling(&mut self, before: &Moment, now: &Moment, at: Instant, cues: &mut Vec<Cue>) {
        let moved = before.seat.as_ref().map(|s| s.channel) != now.seat.as_ref().map(|s| s.channel);
        if let Some(call) = self.calling {
            let over = match &now.seat {
                None => true,
                Some(seat) => moved || has_company(seat) || seat.declined.len() >= seat.rings,
            };
            if over {
                self.calling = None;
                if call.ringing {
                    cues.push(Cue::StopRing(Ring::Outgoing));
                }
            }
        }
        // Maybe you started a call: you're alone in a conversation's call that wasn't
        // ringing you. Answering one is joining it too, and its ring can stop before
        // the others in it show up, so the ringing back waits (see `tick`).
        if let (true, Some(seat)) = (moved, &now.seat) {
            let answering = before.ringing.contains(&seat.channel);
            if seat.rings > 0 && is_alone(seat) && !answering {
                self.calling = Some(Calling {
                    since: at,
                    ringing: false,
                });
            }
        }
    }

    /// Others joining, leaving or declining the call you're in. Only between two
    /// moments that both know who's there: offline that is forgotten, and the
    /// reconnect's snapshot is a fresh baseline, so a network blip says nothing.
    fn people(&mut self, before: &Seat, now: &Seat, at: Instant, cues: &mut Vec<Cue>) {
        let (Some(was), Some(is)) = (&before.others, &now.others) else {
            return;
        };
        // Someone declining matters while you're waiting for people, not once the
        // call is going.
        let declined = now.declined.difference(&before.declined).next().is_some();
        if declined && is.is_empty() {
            cues.push(Cue::Play(Sound::CallEnded));
        }
        let settling = self
            .seated_at
            .is_some_and(|seated| at.duration_since(seated) < SETTLE);
        if settling {
            return;
        }
        let sound = if is.difference(was).next().is_some() {
            Sound::JoinOther
        } else if was.difference(is).next().is_some() {
            Sound::LeaveOther
        } else {
            return;
        };
        cues.extend(self.debounced(sound, at));
    }

    /// `sound`, unless it played within the last [`BURST`].
    fn debounced(&mut self, sound: Sound, at: Instant) -> Option<Cue> {
        let recent = self
            .played
            .get(&sound)
            .is_some_and(|last| at.duration_since(*last) < BURST);
        if recent {
            return None;
        }
        self.played.insert(sound, at);
        Some(Cue::Play(sound))
    }
}

/// Someone else is known to be in the seat's call.
fn has_company(seat: &Seat) -> bool {
    seat.others.as_ref().is_some_and(|o| !o.is_empty())
}

/// Nobody else is known to be in it (unknown isn't alone).
fn is_alone(seat: &Seat) -> bool {
    seat.others.as_ref().is_some_and(BTreeSet::is_empty)
}

/// Mute and deafen: deafening changes both, and says the bigger thing.
fn choice_cue(before: VoiceChoice, now: VoiceChoice, cues: &mut Vec<Cue>) {
    let sound = match (
        before.self_deaf,
        now.self_deaf,
        before.self_mute,
        now.self_mute,
    ) {
        (false, true, ..) => Sound::Deafen,
        (true, false, ..) => Sound::Undeafen,
        (.., false, true) => Sound::Mute,
        (.., true, false) => Sound::Unmute,
        _ => return,
    };
    cues.push(Cue::Play(sound));
}

/// What a new message is, for deciding whether it gets a sound.
#[derive(Debug, Clone, Copy, Default)]
pub struct Arrival {
    /// YAPP's window is in front.
    pub focused: bool,
    /// The channel has more unread messages than before (someone else wrote).
    pub more_unread: bool,
    /// A direct or group conversation.
    pub direct: bool,
    /// You muted the channel or conversation.
    pub muted: bool,
    /// The newest message mentioning you is new.
    pub mentions_you: bool,
    /// The newest message was sent without notifying (#165).
    pub silent: bool,
    /// A reply in a thread you don't follow (ADR-0015).
    pub unfollowed_thread: bool,
}

/// A message deserves a sound when you aren't looking and it is for you: a
/// conversation you haven't muted, or a mention anywhere (mentions get through mutes,
/// as their badges do). Never one sent silently (#165), nor a reply in a thread you
/// don't follow: a followed thread's replies go by the rules of its channel.
pub fn message_deserves_sound(a: Arrival) -> bool {
    let for_you = (a.direct && !a.muted) || a.mentions_you;
    !a.focused && a.more_unread && !a.silent && !a.unfollowed_thread && for_you
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(n: u128) -> UserId {
        UserId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn channel(n: u128) -> ChannelId {
        ChannelId::from_uuid(uuid::Uuid::from_u128(n))
    }

    /// In `ch`'s voice room with `others`.
    fn room(ch: u128, others: &[u128]) -> Moment {
        Moment {
            seat: Some(Seat {
                channel: channel(ch),
                rings: 0,
                others: Some(others.iter().map(|&n| user(n)).collect()),
                declined: BTreeSet::new(),
            }),
            ..Moment::default()
        }
    }

    /// In the call of a conversation with `invited` others, `others` of them in it.
    fn call(ch: u128, invited: usize, others: &[u128]) -> Moment {
        let mut m = room(ch, others);
        m.seat.as_mut().unwrap().rings = invited;
        m
    }

    fn declined(mut m: Moment, who: &[u128]) -> Moment {
        m.seat.as_mut().unwrap().declined = who.iter().map(|&n| user(n)).collect();
        m
    }

    /// The same seat, with who else is in it unknown: offline, or reconnecting.
    fn unknown(mut m: Moment) -> Moment {
        m.seat.as_mut().unwrap().others = None;
        m
    }

    fn ringing(mut m: Moment, ch: u128) -> Moment {
        m.ringing.insert(channel(ch));
        m
    }

    fn muted(mut m: Moment, self_mute: bool, self_deaf: bool) -> Moment {
        m.choice = VoiceChoice {
            self_mute,
            self_deaf,
        };
        m
    }

    /// Feeds moments `ms` apart, returning each one's cues.
    struct Script {
        cues: Cues,
        t0: Instant,
        now: Duration,
    }

    impl Script {
        fn new(first: Moment) -> Self {
            let mut cues = Cues::default();
            let t0 = Instant::now();
            assert_eq!(
                cues.observe(first, t0),
                vec![],
                "the first moment is a baseline"
            );
            Script {
                cues,
                t0,
                now: Duration::ZERO,
            }
        }

        fn after(&mut self, ms: u64, m: Moment) -> Vec<Cue> {
            self.now += Duration::from_millis(ms);
            self.cues.observe(m, self.t0 + self.now)
        }

        fn tick_after(&mut self, ms: u64) -> Vec<Cue> {
            self.now += Duration::from_millis(ms);
            self.cues.tick(self.t0 + self.now)
        }
    }

    use Cue::{Play, Ring as StartRing, StopRing};

    #[test]
    fn opening_the_app_mid_call_plays_nothing() {
        let mut s = Script::new(room(1, &[2, 3]));
        assert_eq!(s.after(10, room(1, &[2, 3])), vec![]);
    }

    #[test]
    fn joining_plays_your_join_and_not_someone_joined_for_who_was_already_there() {
        let mut s = Script::new(Moment::default());
        assert_eq!(s.after(0, room(1, &[])), vec![Play(Sound::JoinSelf)]);
        // The people already there show up a moment after your seat does.
        assert_eq!(s.after(200, room(1, &[2, 3])), vec![]);
        assert_eq!(
            s.after(5000, room(1, &[2, 3, 4])),
            vec![Play(Sound::JoinOther)]
        );
    }

    #[test]
    fn a_burst_of_people_joining_plays_one_sound() {
        let mut s = Script::new(room(1, &[]));
        let mut heard = Vec::new();
        for n in 2..7 {
            let others: Vec<u128> = (2..=n).collect();
            heard.extend(s.after(100, room(1, &others)));
        }
        assert_eq!(heard, vec![Play(Sound::JoinOther)]);
        assert_eq!(
            s.after(3000, room(1, &[2, 3])),
            vec![Play(Sound::LeaveOther)]
        );
    }

    #[test]
    fn leaving_or_moving_rooms_says_so() {
        let mut s = Script::new(room(1, &[2]));
        assert_eq!(s.after(10, room(9, &[2])), vec![Play(Sound::JoinSelf)]);
        assert_eq!(s.after(10, Moment::default()), vec![Play(Sound::LeaveSelf)]);
    }

    #[test]
    fn leaving_by_yourself_unseen_is_silent() {
        let mut s = Script::new(room(1, &[]));
        let left = Moment {
            left_unseen: true,
            ..Moment::default()
        };
        assert_eq!(s.after(10, left), vec![]);
        assert_eq!(s.after(10, room(1, &[])), vec![Play(Sound::JoinSelf)]);
    }

    #[test]
    fn a_room_someone_moved_you_to_isnt_one_you_joined() {
        let mut s = Script::new(room(1, &[2]));
        let moved = Moment {
            moved: true,
            ..room(9, &[])
        };
        assert_eq!(s.after(10, moved.clone()), vec![]);
        // Those already there show up a moment later, as after joining.
        let with_people = Moment {
            moved: true,
            ..room(9, &[3])
        };
        assert_eq!(s.after(200, with_people), vec![]);
        assert_eq!(s.after(5000, room(1, &[2])), vec![Play(Sound::JoinSelf)]);
    }

    #[test]
    fn a_network_blip_says_nothing_about_people() {
        // Offline, who's in the call is forgotten; the reconnect brings them back.
        let mut s = Script::new(room(1, &[2, 3]));
        assert_eq!(s.after(3000, unknown(room(1, &[2, 3]))), vec![]);
        assert_eq!(s.after(3000, room(1, &[2, 3])), vec![]);
    }

    #[test]
    fn the_first_snapshot_after_reconnecting_is_a_fresh_baseline() {
        let mut s = Script::new(room(1, &[2, 3]));
        s.after(3000, unknown(room(1, &[2, 3])));
        // 3 left while we were away: old news by now.
        assert_eq!(s.after(3000, room(1, &[2])), vec![]);
        assert_eq!(
            s.after(3000, room(1, &[2, 4])),
            vec![Play(Sound::JoinOther)]
        );
    }

    #[test]
    fn mute_and_deafen_say_which_and_deafen_wins() {
        let mut s = Script::new(room(1, &[2]));
        assert_eq!(
            s.after(10, muted(room(1, &[2]), true, false)),
            vec![Play(Sound::Mute)]
        );
        assert_eq!(
            s.after(10, muted(room(1, &[2]), false, false)),
            vec![Play(Sound::Unmute)]
        );
        assert_eq!(
            s.after(10, muted(room(1, &[2]), true, true)),
            vec![Play(Sound::Deafen)]
        );
        assert_eq!(
            s.after(10, muted(room(1, &[2]), false, false)),
            vec![Play(Sound::Undeafen)]
        );
    }

    #[test]
    fn a_call_rings_you_until_it_stops() {
        let mut s = Script::new(Moment::default());
        assert_eq!(
            s.after(10, ringing(Moment::default(), 5)),
            vec![StartRing(Ring::Incoming)]
        );
        // A second call ringing too doesn't start another ring.
        assert_eq!(
            s.after(10, ringing(ringing(Moment::default(), 5), 6)),
            vec![]
        );
        assert_eq!(
            s.after(10, Moment::default()),
            vec![StopRing(Ring::Incoming)]
        );
    }

    #[test]
    fn answering_stops_the_ring_and_plays_your_join_but_never_rings_back() {
        let mut s = Script::new(ringing(Moment::default(), 5));
        // The seat can arrive before the caller shows up in it.
        let cues = s.after(10, call(5, 1, &[]));
        assert_eq!(cues, vec![StopRing(Ring::Incoming), Play(Sound::JoinSelf)]);
        assert_eq!(s.after(100, call(5, 1, &[2])), vec![]);
    }

    #[test]
    fn starting_a_call_rings_back_until_someone_answers() {
        let mut s = Script::new(Moment::default());
        assert_eq!(s.after(10, call(5, 1, &[])), vec![Play(Sound::JoinSelf)]);
        assert_eq!(s.cues.next_tick(), Some(s.t0 + s.now + SETTLE));
        assert_eq!(s.tick_after(1000), vec![], "still settling");
        assert_eq!(s.tick_after(500), vec![StartRing(Ring::Outgoing)]);
        assert!(s.cues.is_calling());
        let cues = s.after(4000, call(5, 1, &[2]));
        assert_eq!(cues, vec![StopRing(Ring::Outgoing), Play(Sound::JoinOther)]);
        assert!(!s.cues.is_calling());
    }

    #[test]
    fn joining_a_call_whose_ring_already_ended_doesnt_ring_back_while_the_others_arrive() {
        // The ring stopped (answered here) before the seat arrived, so this looks like
        // starting a call until the others show up.
        let mut s = Script::new(ringing(Moment::default(), 5));
        assert_eq!(
            s.after(10, Moment::default()),
            vec![StopRing(Ring::Incoming)]
        );
        assert_eq!(s.after(10, call(5, 3, &[])), vec![Play(Sound::JoinSelf)]);
        assert_eq!(s.after(200, call(5, 3, &[2, 3])), vec![]);
        assert_eq!(s.tick_after(2000), vec![], "never rang back");
        assert_eq!(s.cues.next_tick(), None);
    }

    #[test]
    fn someone_declining_a_call_already_going_says_nothing() {
        let mut s = Script::new(call(5, 3, &[2]));
        assert_eq!(s.after(10, declined(call(5, 3, &[2]), &[3])), vec![]);
    }

    #[test]
    fn joining_a_voice_room_alone_rings_nobody() {
        let mut s = Script::new(Moment::default());
        assert_eq!(s.after(10, room(1, &[])), vec![Play(Sound::JoinSelf)]);
    }

    #[test]
    fn when_everyone_declines_the_ringing_stops_with_the_ended_sound() {
        let mut s = Script::new(Moment::default());
        s.after(10, call(5, 2, &[]));
        s.tick_after(1500);
        // One of two declining: they're out, the other still rings.
        let cues = s.after(2000, declined(call(5, 2, &[]), &[2]));
        assert_eq!(cues, vec![Play(Sound::CallEnded)]);
        let cues = s.after(2000, declined(call(5, 2, &[]), &[2, 3]));
        assert_eq!(cues, vec![StopRing(Ring::Outgoing), Play(Sound::CallEnded)]);
    }

    #[test]
    fn a_call_nobody_answers_stops_ringing_back_when_the_server_gives_up() {
        let mut s = Script::new(Moment::default());
        s.after(10, call(5, 1, &[]));
        assert_eq!(s.tick_after(1_500), vec![StartRing(Ring::Outgoing)]);
        assert_eq!(s.tick_after(27_500), vec![]);
        let cues = s.tick_after(1_000);
        assert_eq!(cues, vec![StopRing(Ring::Outgoing), Play(Sound::CallEnded)]);
        assert_eq!(s.tick_after(5_000), vec![], "once");
    }

    #[test]
    fn hanging_up_while_it_rings_stops_the_ringing() {
        let mut s = Script::new(Moment::default());
        s.after(10, call(5, 1, &[]));
        s.tick_after(1500);
        let cues = s.after(1000, Moment::default());
        assert_eq!(cues, vec![Play(Sound::LeaveSelf), StopRing(Ring::Outgoing)]);
    }

    #[test]
    fn messages_in_a_burst_play_once() {
        let mut cues = Cues::default();
        let t0 = Instant::now();
        assert_eq!(cues.message(t0), vec![Play(Sound::Message)]);
        assert_eq!(cues.message(t0 + Duration::from_millis(300)), vec![]);
        assert_eq!(
            cues.message(t0 + Duration::from_secs(3)),
            vec![Play(Sound::Message)]
        );
    }

    #[test]
    fn only_messages_for_you_while_you_are_away_get_a_sound() {
        let away = Arrival {
            more_unread: true,
            ..Arrival::default()
        };
        let dm = Arrival {
            direct: true,
            ..away
        };
        assert!(message_deserves_sound(dm));
        assert!(
            !message_deserves_sound(Arrival {
                focused: true,
                ..dm
            }),
            "you're looking"
        );
        assert!(
            !message_deserves_sound(Arrival { muted: true, ..dm }),
            "a muted conversation"
        );
        assert!(
            !message_deserves_sound(Arrival {
                more_unread: false,
                ..dm
            }),
            "nothing new"
        );
        assert!(!message_deserves_sound(away), "chatter in a channel");
        let mention = Arrival {
            mentions_you: true,
            muted: true,
            ..away
        };
        assert!(
            message_deserves_sound(mention),
            "mentions get through a mute"
        );
        let quiet = |a: Arrival| Arrival { silent: true, ..a };
        assert!(!message_deserves_sound(quiet(dm)), "sent silently");
        assert!(!message_deserves_sound(quiet(mention)), "a silent mention");
    }

    /// Threads slice 6b, the sound half (the badge half is in `thread_follows.rs`): a
    /// followed thread's reply sounds by its channel's rules; an unfollowed one never.
    #[test]
    fn an_unfollowed_thread_never_badges_or_sounds() {
        let in_a_dm = Arrival {
            more_unread: true,
            direct: true,
            ..Arrival::default()
        };
        let mentioned = Arrival {
            more_unread: true,
            mentions_you: true,
            ..Arrival::default()
        };
        assert!(
            message_deserves_sound(in_a_dm),
            "followed, in a conversation"
        );
        assert!(message_deserves_sound(mentioned), "followed, mentioned");
        let unfollowed = |a: Arrival| Arrival {
            unfollowed_thread: true,
            ..a
        };
        assert!(!message_deserves_sound(unfollowed(in_a_dm)));
        assert!(
            !message_deserves_sound(unfollowed(mentioned)),
            "not even a mention"
        );
    }
}
