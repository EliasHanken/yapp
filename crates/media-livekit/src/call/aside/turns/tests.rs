//! The turns on their own, piece by piece, with real tracks and a clock of the test's own.
//! What goes out is followed to the track that's open then, and to those that are for the
//! next few pieces, as it may still be on its way.

use std::sync::Arc;

use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::prelude::{AudioSourceOptions, RtcAudioSource};
use yapp_client_core::call::{CallEvents, PersonVolumes};

use super::*;
use crate::direct::{Beside, Patience};
use crate::gate::{Gate, Gated};
use crate::noise::{CaptureNoise, FRAME};
use crate::own_volumes::OwnVolumes;

const PIECE: Duration = Duration::from_millis(10);

/// So many pieces, the last to go out with them, may still be on their way.
const ON_ITS_WAY: usize = 3;

/// And so many that go out later in the same track carry it once more: each packet has the
/// one before in it, twice over (RED, and what Opus adds itself).
const CARRIED_ALONG: usize = 5;

/// So many pieces after a mute may go out in full.
const AFTER_A_MUTE: usize = 1;

/// Whom a piece was said for: the room, nobody while you're muted, or those chosen then, by
/// a number of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum For {
    Room,
    Nobody,
    Few(usize),
}

/// A piece as it went out, and which tracks were open as it did.
struct Out {
    said_for: Option<For>,
    room: bool,
    /// Your voice would go straight to someone's device.
    directly: bool,
    /// Those who may have the second track, if it's open.
    few: Option<usize>,
    /// Which second track there is.
    aside: String,
    /// The microphone gave a piece.
    gave: bool,
}

struct You {
    turns: Turns,
    microphone: Microphone,
    direct: Direct,
    aside: LocalAudioTrack,
    gated: Gated,
    now: Instant,
    /// Not muted.
    sends: bool,
    /// The key.
    held: bool,
    chosen: usize,
    /// Who may have the second track by the last list.
    listed: usize,
    way: Way,
    /// For whom each piece was said, by its number.
    said: Vec<For>,
    out: Vec<Out>,
}

impl You {
    fn new(send: bool) -> You {
        let options = AudioSourceOptions::default();
        let source = RtcAudioSource::Native(NativeAudioSource::new(options, 48_000, 1, 1000));
        let track = LocalAudioTrack::create_audio_track("microphone", source.clone());
        let gate = Gate::default();
        let microphone = Microphone::new(track, gate.clone(), send, true, Arc::new(|_| {}), None);
        let direct = Direct::new(Beside {
            source,
            voices: Arc::default(),
            own_volumes: Arc::new(OwnVolumes::new(false, PersonVolumes::new())),
            hear: None,
            set_chain: None,
            events: CallEvents::channel().0,
            patience: Patience::default(),
        });
        direct.send(send);
        let aside = microphone.new_aside();
        microphone.tried_aside();
        let (noise, _) = CaptureNoise::new(false);
        You {
            turns: Turns::new(microphone.clone(), direct.clone()),
            aside,
            microphone,
            direct,
            gated: Gated::new(noise, gate),
            now: Instant::now(),
            sends: send,
            held: false,
            chosen: 0,
            listed: 0,
            way: Way {
                there: true,
                theirs_alone: true,
                taken: true,
            },
            said: Vec::new(),
            out: Vec::new(),
        }
    }

    fn is_open(track: &LocalAudioTrack) -> bool {
        !track.is_muted() && track.is_enabled()
    }

    fn send(&mut self, send: bool) {
        self.sends = send;
        self.microphone.send(send);
        self.direct.send(send);
    }

    fn hold(&mut self, held: bool) {
        self.held = held;
        if held {
            self.turns.key_down(self.now);
        }
    }

    /// Someone who wasn't chosen before is.
    fn choose_others(&mut self) {
        self.chosen += 1;
        self.turns.someone_new(self.now);
    }

    /// The list, once whoever is new may come on it, with another track if that takes one.
    fn list(&mut self) {
        if self.turns.needs_another() && self.listed != self.chosen {
            self.aside = self.microphone.new_aside();
            self.microphone.tried_aside();
            self.turns.has_another();
        }
        if self.turns.may_let_in() {
            self.listed = self.chosen;
        }
    }

    /// You say one more piece, unless the microphone gives nothing.
    fn says(&mut self, gives: bool) {
        self.now += PIECE;
        let way = Way {
            there: self.way.there && self.listed == self.chosen,
            ..self.way
        };
        self.turns.go_on(self.held, way, self.now);
        let room = You::is_open(&self.microphone.track());
        let aside = You::is_open(&self.aside);
        let mut said_for = None;
        // With both shut a microphone stops.
        if gives && (room || aside) {
            self.said.push(match self.held {
                true => For::Few(self.chosen),
                false if self.sends => For::Room,
                false => For::Nobody,
            });
            let mut piece = vec![self.said.len() as f32; FRAME];
            self.gated.process_frame(&mut piece);
            // A whole one: what falls silent after one isn't.
            if piece[0] != 0.0 && piece.iter().all(|sample| *sample == piece[0]) {
                said_for = Some(self.said[piece[0] as usize - 1]);
            }
        }
        self.out.push(Out {
            said_for,
            room,
            directly: self.direct.sends(),
            few: aside.then_some(self.listed),
            aside: self.aside.rtc_track().id(),
            gave: gives,
        });
    }

    fn say(&mut self, pieces: usize) {
        for _ in 0..pieces {
            self.says(true);
        }
    }

    /// How many pieces said for `whom` went out.
    fn went_out(&self, whom: For) -> usize {
        self.out
            .iter()
            .filter(|out| out.said_for == Some(whom))
            .count()
    }

    /// Nothing went out while a track was open that isn't for those it was said for, nor in
    /// the next few pieces. What was said to all, all may hear.
    fn nobody_else(&self) {
        for (n, out) in self.out.iter().enumerate() {
            let Some(said_for) = out.said_for else {
                continue;
            };
            // What comes just after a mute still goes out in that track.
            let from = n.saturating_sub(AFTER_A_MUTE);
            for near in self.out[from..].iter().take(AFTER_A_MUTE + ON_ITS_WAY) {
                let well = match said_for {
                    For::Room => true,
                    For::Nobody => false,
                    For::Few(whom) => {
                        let theirs = near.few.is_none_or(|few| few == whom);
                        theirs && !near.room && !near.directly
                    }
                };
                assert!(well, "piece {n}, said for {said_for:?}");
            }
            let For::Few(whom) = said_for else {
                continue;
            };
            let after = self.out[n + 1..].iter();
            let later_in_it = after.filter(|then| then.gave && then.aside == out.aside);
            for few in later_in_it.filter_map(|then| then.few).take(CARRIED_ALONG) {
                assert_eq!(few, whom, "piece {n} is carried along to others");
            }
        }
    }
}

#[tokio::test]
async fn all_you_say_with_the_key_down_goes_to_them_and_nothing_else_does() {
    let mut you = You::new(true);
    you.say(10);
    assert_eq!(you.went_out(For::Room), 10);
    you.hold(true);
    you.say(100);
    let at_once = you.went_out(For::Few(0));
    assert!(at_once >= 90, "{at_once} of 100, held up for a few");
    you.hold(false);
    let again = AGAIN.div_duration_f32(PIECE) as usize;
    you.say(again - 1);
    assert_eq!(you.went_out(For::Few(0)), 100, "the end of it too");
    assert_eq!(you.went_out(For::Room), 10, "not yet");
    you.say(10);
    assert!(you.went_out(For::Room) >= 15);
    assert!(you.direct.sends(), "directly too, as before");
    you.nobody_else();
}

#[tokio::test]
async fn muted_you_start_at_once_and_the_room_never_hears_you() {
    let mut you = You::new(false);
    you.say(10);
    you.hold(true);
    you.say(20);
    assert!(you.went_out(For::Few(0)) >= 15);
    you.hold(false);
    you.say(100);
    assert_eq!(you.went_out(For::Few(0)), 20);
    assert_eq!(you.went_out(For::Room), 0);
    you.nobody_else();
}

#[tokio::test]
async fn with_no_way_to_them_nobody_hears_you_and_the_room_does_after() {
    let mut you = You::new(true);
    you.way = Way::default();
    you.hold(true);
    you.say(300);
    assert_eq!(you.went_out(For::Few(0)) + you.went_out(For::Room), 0);
    // What you said that long ago isn't said now.
    you.way.there = true;
    you.way.theirs_alone = true;
    you.way.taken = true;
    you.say(100);
    let heard = you.went_out(For::Few(0));
    assert!((90..=100).contains(&heard), "{heard}");
    you.way = Way::default();
    you.say(100);
    assert_eq!(you.went_out(For::Few(0)), heard, "lost again");
    you.hold(false);
    you.say(50);
    assert!(you.went_out(For::Room) >= 10);
    you.nobody_else();
}

#[tokio::test]
async fn while_it_isnt_sure_who_gets_it_it_waits() {
    let mut you = You::new(true);
    you.hold(true);
    you.say(20);
    you.way.theirs_alone = false;
    you.turns.wait();
    let before = you.went_out(For::Few(0));
    you.say(30);
    assert_eq!(you.went_out(For::Few(0)), before);
    you.way.theirs_alone = true;
    you.say(30);
    you.hold(false);
    you.say(40);
    assert_eq!(you.went_out(For::Few(0)), 80, "none of it is lost");
    you.nobody_else();
}

#[tokio::test]
async fn whoever_is_new_gets_nothing_said_before() {
    let mut you = You::new(true);
    you.hold(true);
    you.say(50);
    you.choose_others();
    for _ in 0..50 {
        you.list();
        you.says(true);
    }
    let (before, after) = (you.went_out(For::Few(0)), you.went_out(For::Few(1)));
    assert!(before >= 40 && after >= 35, "{before} and {after}");
    you.nobody_else();
}

/// What only a stuck microphone does is no reason to leave the room without you.
#[tokio::test]
async fn a_microphone_that_gives_nothing_holds_nothing_up() {
    let mut you = You::new(true);
    you.hold(true);
    for _ in 0..100 {
        you.says(false);
    }
    assert!(you.turns.is_aside());
    you.hold(false);
    for _ in 0..100 {
        you.says(false);
    }
    you.say(10);
    assert!(you.went_out(For::Room) >= 5);
    you.nobody_else();
}

/// It stopped before the end of a word was followed by silence: whoever is new would get that
/// end with the first they hear.
#[tokio::test]
async fn after_the_microphone_stopped_whoever_is_new_gets_another_track() {
    for others in [true, false] {
        let mut you = You::new(true);
        you.hold(true);
        you.say(50);
        you.hold(false);
        for _ in 0..100 {
            you.says(false);
        }
        if others {
            you.choose_others();
        }
        let before = you.aside.rtc_track().id();
        you.hold(true);
        for _ in 0..30 {
            you.list();
            you.says(true);
        }
        assert!(you.went_out(For::Few(you.chosen)) >= 15);
        assert_eq!(before != you.aside.rtc_track().id(), others);
        you.nobody_else();
    }
}

/// Everything at once, in any order. `YAPP_ASIDE_SEED` runs one seed again.
#[tokio::test]
async fn whatever_happens_each_piece_goes_where_it_was_meant_to() {
    let given = std::env::var("YAPP_ASIDE_SEED").ok();
    let seeds = match given.and_then(|seed| seed.parse().ok()) {
        Some(seed) => vec![seed],
        None => (0..40).map(|_| fastrand::u64(..)).collect(),
    };
    let mut to_few = 0;
    for seed in seeds {
        println!("YAPP_ASIDE_SEED={seed}");
        let mut rng = fastrand::Rng::with_seed(seed);
        let mut you = You::new(true);
        let mut gives = true;
        for _ in 0..2_000 {
            match rng.u32(..100) {
                0..3 => {
                    let held = !you.held;
                    you.hold(held);
                }
                3 => you.choose_others(),
                4 => you.send(rng.bool()),
                5 => you.way.there = !you.way.there,
                6 | 7 => {
                    you.way.theirs_alone = !you.way.theirs_alone;
                    if !you.way.theirs_alone {
                        you.turns.wait();
                    }
                }
                8 => gives = rng.u32(..4) > 0,
                9..20 => you.list(),
                20 => you.way.there = true,
                _ => {}
            }
            you.says(gives);
        }
        you.nobody_else();
        to_few += (0..=you.chosen)
            .map(|n| you.went_out(For::Few(n)))
            .sum::<usize>();
    }
    assert!(to_few > 1_000, "and much of it did: {to_few}");
}
