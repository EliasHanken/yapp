//! The app's sounds (docs/design/sounds.md): which moments get one ([`cues`]), how a
//! ring repeats ([`ring`]), and playing them ([`mixer`], [`output`]). The files are
//! compiled in; `tools/sounds/generate.py` makes them.
//!
//! `YAPP_SOUNDS=off` silences the app (for working on a machine that may be on a call).

use std::time::Instant;

use yapp_client_core::{ClientHandle, SoundGroup, SoundPrefs};
use yapp_domain::Status;

pub mod cues;
mod hooks;
mod mixer;
mod output;
pub mod ring;
mod wav;

use cues::{Cue, Cues, Moment};
use output::Output;

/// One of the app's sounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sound {
    RingIncoming,
    RingOutgoing,
    JoinSelf,
    LeaveSelf,
    JoinOther,
    LeaveOther,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    CallEnded,
    Message,
}

impl Sound {
    #[cfg(test)]
    const ALL: [Sound; 12] = [
        Sound::RingIncoming,
        Sound::RingOutgoing,
        Sound::JoinSelf,
        Sound::LeaveSelf,
        Sound::JoinOther,
        Sound::LeaveOther,
        Sound::Mute,
        Sound::Unmute,
        Sound::Deafen,
        Sound::Undeafen,
        Sound::CallEnded,
        Sound::Message,
    ];

    /// The WAV file, as compiled in.
    fn file(self) -> &'static [u8] {
        macro_rules! sound {
            ($name:literal) => {
                include_bytes!(concat!("../assets/sounds/", $name, ".wav"))
            };
        }
        match self {
            Sound::RingIncoming => sound!("ring_incoming"),
            Sound::RingOutgoing => sound!("ring_outgoing"),
            Sound::JoinSelf => sound!("join_self"),
            Sound::LeaveSelf => sound!("leave_self"),
            Sound::JoinOther => sound!("join_other"),
            Sound::LeaveOther => sound!("leave_other"),
            Sound::Mute => sound!("mute"),
            Sound::Unmute => sound!("unmute"),
            Sound::Deafen => sound!("deafen"),
            Sound::Undeafen => sound!("undeafen"),
            Sound::CallEnded => sound!("call_ended"),
            Sound::Message => sound!("message"),
        }
    }

    /// The samples. A test reads every file, so a bad one is a build bug; it would
    /// play as silence rather than take the app down.
    fn pcm(self) -> wav::Pcm<'static> {
        wav::read(self.file()).unwrap_or_default()
    }

    /// The setting that turns it off.
    pub fn group(self) -> SoundGroup {
        match self {
            Sound::RingIncoming | Sound::RingOutgoing | Sound::CallEnded => SoundGroup::Calls,
            Sound::JoinOther | Sound::LeaveOther => SoundGroup::People,
            Sound::JoinSelf
            | Sound::LeaveSelf
            | Sound::Mute
            | Sound::Unmute
            | Sound::Deafen
            | Sound::Undeafen => SoundGroup::Yours,
            Sound::Message => SoundGroup::Messages,
        }
    }
}

/// How loud `sound` plays, or `None` when it shouldn't. Do Not Disturb silences what
/// comes to you unasked (a call ringing you, a message); the ring card still shows.
pub fn gain(sound: Sound, prefs: &SoundPrefs, status: Status) -> Option<f32> {
    let unasked = matches!(sound, Sound::RingIncoming | Sound::Message);
    if !prefs.plays(sound.group()) || (unasked && status == Status::DoNotDisturb) {
        return None;
    }
    Some(prefs.gain())
}

/// The shell's sounds: turns what it sees into cues and plays them.
pub struct Sounds {
    cues: Cues,
    /// `None` when sounds are off for this run (`YAPP_SOUNDS=off`, a fixture); the
    /// output thread starts with the first sound.
    output: Option<Option<Output>>,
    /// The newest mention of you noted (see [`Sounds::note_mention`]).
    last_mention: Option<i64>,
}

impl Sounds {
    /// `audible: false` never opens an output.
    pub fn new(audible: bool) -> Self {
        Sounds {
            cues: Cues::default(),
            output: audible.then_some(None),
            last_mention: None,
        }
    }

    /// Whether this run plays sounds at all.
    pub fn is_audible(&self) -> bool {
        self.output.is_some()
    }

    /// Whether sounds may play in this run: not when `YAPP_SOUNDS=off`.
    pub fn allowed_by_env() -> bool {
        std::env::var("YAPP_SOUNDS").map_or(true, |v| v != "off")
    }

    /// React to the client's state now.
    pub fn observe(&mut self, moment: Moment, client: &ClientHandle) {
        let cues = self.cues.observe(moment, Instant::now());
        self.act(cues, client);
    }

    /// Time has passed: see [`Sounds::next_tick`].
    pub fn tick(&mut self, client: &ClientHandle) {
        let cues = self.cues.tick(Instant::now());
        self.act(cues, client);
    }

    /// When [`Sounds::tick`] should next run, if ever (a call you started rings back,
    /// then gives up).
    pub fn next_tick(&self) -> Option<Instant> {
        self.cues.next_tick()
    }

    /// A message that deserves a sound arrived (see [`cues::message_deserves_sound`]).
    pub fn message(&mut self, client: &ClientHandle) {
        let cues = self.cues.message(Instant::now());
        self.act(cues, client);
    }

    /// Your status changed: going Do Not Disturb silences a call already ringing you
    /// (its card stays).
    pub fn status_changed(&mut self, client: &ClientHandle) {
        if client.my_status() == Status::DoNotDisturb
            && let Some(Some(output)) = &self.output
        {
            output.stop(ring::Ring::Incoming);
        }
    }

    /// Note the newest mention of you in some place (by local id, which grows as they
    /// arrive): whether it came after every one noted before. The shell notes it on
    /// leaving the window too, so a mention you already saw never sounds later for
    /// someone else's message; and a channel's and a thread's checks never replay each
    /// other's.
    pub fn note_mention(&mut self, newest: Option<i64>) -> bool {
        let Some(newest) = newest else {
            return false;
        };
        let news = self.last_mention.is_none_or(|noted| newest > noted);
        if news {
            self.last_mention = Some(newest);
        }
        news
    }

    fn act(&mut self, cues: Vec<Cue>, client: &ClientHandle) {
        if cues.is_empty() {
            return;
        }
        let Some(output) = self.output.as_mut() else {
            return;
        };
        let output = output.get_or_insert_with(Output::start);
        let prefs = client.sound_prefs();
        let status = client.my_status();
        output.use_device(speakers(client));
        for cue in cues {
            match cue {
                Cue::Play(sound) => {
                    if let Some(g) = gain(sound, &prefs, status) {
                        output.play(sound, g);
                    }
                }
                Cue::Ring(ring) => {
                    if let Some(g) = gain(ring.sound(), &prefs, status) {
                        output.ring(ring, g);
                    }
                }
                // Always: a ring started before the settings changed must still stop.
                Cue::StopRing(ring) => output.stop(ring),
            }
        }
    }
}

/// The speakers calls use, by name, so sounds come out of the same place; `None`
/// follows the system default (also while the pick is unplugged).
fn speakers(client: &ClientHandle) -> Option<String> {
    let output = client.audio_devices().output;
    match output.missing {
        true => None,
        false => output.chosen.map(|d| d.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::Ring;

    #[test]
    fn a_mention_is_new_once_and_only_after_the_last_one_seen() {
        let mut sounds = Sounds::new(false);
        // Leaving the window notes the newest mention so far: it's not news later.
        sounds.note_mention(Some(7));
        assert!(!sounds.note_mention(Some(7)));
        assert!(sounds.note_mention(Some(8)));
        assert!(!sounds.note_mention(Some(8)));
        assert!(!sounds.note_mention(None));
    }

    /// Review of #230: a channel's and a thread's checks each note their own newest
    /// mention; one noted earlier by the other is never news again.
    #[test]
    fn an_older_mention_noted_by_another_check_is_not_news_again() {
        let mut sounds = Sounds::new(false);
        assert!(sounds.note_mention(Some(10)), "the thread's");
        assert!(sounds.note_mention(Some(12)), "the channel's, newer");
        assert!(!sounds.note_mention(Some(10)), "the thread's again");
        assert!(!sounds.note_mention(Some(11)), "older than one noted");
    }

    #[test]
    fn every_sound_file_is_ours_and_not_empty() {
        for sound in Sound::ALL {
            let pcm = wav::read(sound.file()).unwrap_or_else(|e| panic!("{sound:?}: {e:?}"));
            assert!(pcm.len() > 1000, "{sound:?}");
        }
    }

    #[test]
    fn a_ring_fits_inside_its_shortest_loop() {
        for ring in [Ring::Incoming, Ring::Outgoing] {
            let seconds = ring.sound().pcm().len() as f32 / wav::RATE as f32;
            let period = ring.nth_loop(0, std::time::Duration::ZERO).period;
            assert!(seconds < period.as_secs_f32(), "{ring:?}: {seconds} s");
        }
    }

    #[test]
    fn do_not_disturb_silences_rings_and_messages_but_not_your_own_actions() {
        let prefs = SoundPrefs::default();
        let dnd = Status::DoNotDisturb;
        assert_eq!(gain(Sound::RingIncoming, &prefs, dnd), None);
        assert_eq!(gain(Sound::Message, &prefs, dnd), None);
        assert_eq!(gain(Sound::Mute, &prefs, dnd), Some(prefs.gain()));
        assert_eq!(
            gain(Sound::RingOutgoing, &prefs, dnd),
            Some(prefs.gain()),
            "you called"
        );
        assert_eq!(
            gain(Sound::RingIncoming, &prefs, Status::Online),
            Some(prefs.gain())
        );
    }

    #[test]
    fn settings_turn_sounds_off_by_group_and_set_their_volume() {
        let mut prefs = SoundPrefs {
            volume: 50,
            ..SoundPrefs::default()
        };
        prefs.set(SoundGroup::People, false);
        assert_eq!(gain(Sound::JoinOther, &prefs, Status::Online), None);
        assert_eq!(gain(Sound::JoinSelf, &prefs, Status::Online), Some(0.25));
        let off = SoundPrefs {
            on: false,
            ..SoundPrefs::default()
        };
        assert!(
            Sound::ALL
                .iter()
                .all(|s| gain(*s, &off, Status::Online).is_none())
        );
    }
}
