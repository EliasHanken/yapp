//! What was closed under someone you're to hear is opened again ([`crate::arriving`]), and
//! never what must stay closed: a talking aside that isn't for you, a share's sound you
//! haven't open, and whoever you muted or turned all the way down.
//! Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::time::Duration;

use livekit::webrtc::audio_source::RtcAudioSource;
use livekit::webrtc::native::playout_processing::PlayoutProcessor;
use yapp_client_core::call::ShareVolume;
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;
use yapp_protocol::share::ShareSlot;

use super::reconnect_tests::{T, Turn, livekit, pass, turn};
use super::voices_tests::{controls, someone, tone_from};
use super::*;
use crate::arriving::silent_once_gone;
use crate::arriving::witness::{Witness, unsaid};
use crate::gate::Gated;
use crate::{Headless, Pace};

/// More than the looks it takes to open something, or to say again that it came.
const SOME_LOOKS: Duration = Duration::from_secs(2);

/// Longer than what was sent before takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// You in a call with ada, who sends her voice, a talking aside and the sound of a share.
struct Two {
    _turn: Turn,
    ada: Room,
    you: LiveKitCall,
    /// Her voice and what she says aside, as they're played.
    played: Witness,
    _aside: JoinHandle<()>,
}

/// Not touched.
struct Untouched;
impl PlayoutProcessor for Untouched {
    fn process(&mut self, _: i32, _: usize, _: &mut [i16]) {}
}

/// `of` sends a talking aside.
async fn talks_aside(of: &Room) -> JoinHandle<()> {
    let sound = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let source = RtcAudioSource::Native(sound.clone());
    let track = LocalAudioTrack::create_audio_track(asides::NAME, source);
    let options = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..Default::default()
    };
    let me = of.local_participant();
    me.publish_track(LocalTrack::Audio(track), options)
        .await
        .unwrap();
    headless::speak(sound, Headless::tone(400.0), Pace::Queued, Gated::passing())
}

impl Two {
    async fn in_a_call() -> Option<Two> {
        let turn = turn().await;
        let media = livekit()?;
        let channel = ChannelId::new();
        let ada = someone(&media, channel).await;
        let engine = LiveKitEngine::headless(Headless {
            say: Arc::new(|_, samples| samples.fill(0)),
            hear: None,
            pace: Pace::default(),
        });
        let played = Witness::default();
        engine.voices.witnessed_by(played.clone());
        let (you, _) = LiveKitCall::connect(
            engine,
            pass(&media, channel, &[MediaSource::Microphone]),
            controls(false),
            PersonVolumes::new(),
            DeviceSelection::default(),
            CallEvents::channel().0,
        )
        .await
        .unwrap();
        for source in [TrackSource::Microphone, TrackSource::ScreenshareAudio] {
            tone_from(&ada, source, 400.0).await.unwrap();
        }
        let aside = talks_aside(&ada).await;
        let two = Two {
            _turn: turn,
            ada,
            you,
            played,
            _aside: aside,
        };
        until("all three are published", || two.sounds().len() == 3).await;
        Some(two)
    }

    fn who(&self) -> String {
        self.ada.local_participant().identity().to_string()
    }

    fn sounds(&self) -> Vec<RemoteTrackPublication> {
        let people = self.you.room.remote_participants().into_values();
        people
            .flat_map(|person| person.track_publications().into_values())
            .collect()
    }

    fn sound(&self, is: impl Fn(&RemoteTrackPublication) -> bool) -> RemoteTrackPublication {
        self.sounds().into_iter().find(is).expect("published")
    }

    fn voice(&self) -> RemoteTrackPublication {
        self.sound(always_heard)
    }

    fn aside(&self) -> RemoteTrackPublication {
        self.sound(asides::is_aside)
    }

    fn share(&self) -> RemoteTrackPublication {
        self.sound(|sound| is_share_sound(sound.source()))
    }

    fn aside_is_for_you(&self, is: bool) {
        self.you
            .hear_asides(is.then(|| self.who()).into_iter().collect());
    }

    fn turn_to(&self, volume: PersonVolume) {
        self.you.set_person_volume(&self.who(), volume);
    }
}

async fn until(what: &str, is: impl Fn() -> bool) {
    let all = async {
        while !is() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let in_time = tokio::time::timeout(T, all).await;
    in_time.unwrap_or_else(|_| panic!("never: {what}"));
}

fn closes(sound: &RemoteTrackPublication) {
    sound.track().expect("here").disable();
}

async fn stays_closed(sounds: &[&RemoteTrackPublication], when: &str) {
    until(when, || sounds.iter().all(|sound| !sound.is_enabled())).await;
    let from = Instant::now();
    while from.elapsed() < SOME_LOOKS {
        for sound in sounds {
            let source = sound.source();
            assert!(!sound.is_enabled(), "{source:?} is opened: {when}");
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn all_you_are_to_hear_is_opened_and_nobody_you_silenced() {
    let Some(two) = Two::in_a_call().await else {
        return;
    };
    two.aside_is_for_you(true);
    two.you
        .watch(&two.who(), ShareSlot::First, ShareFrames::new(|_| {}));
    let (voice, aside, share) = (two.voice(), two.aside(), two.share());
    let all = [&voice, &aside, &share];
    let all_open = || all.iter().all(|sound| sound.is_enabled());
    until("all come", all_open).await;
    for sound in all {
        closes(sound);
    }
    until("all are opened again", all_open).await;

    let theirs = [&voice, &aside];
    let you = |volume| two.turn_to(volume);
    let muted = PersonVolume::default().muted(true);
    for (silent, when) in [(muted, "muted"), (PersonVolume::new(0), "at volume 0")] {
        you(silent);
        stays_closed(&theirs, when).await;
        assert!(share.is_enabled(), "their share is another matter");
        you(PersonVolume::default());
        until("heard again", all_open).await;
    }

    two.you.set_share_volume(&two.who(), ShareVolume::SILENT);
    stays_closed(&[&share], "a share at volume 0").await;
    two.you.set_share_volume(&two.who(), ShareVolume::FULL);
    until("the share is heard again", all_open).await;
    two.you.unwatch(&two.who(), ShareSlot::First);
    stays_closed(&[&share], "a share you closed").await;
    two.you
        .watch(&two.who(), ShareSlot::First, ShareFrames::new(|_| {}));
    until("the share is opened", all_open).await;

    two.you.apply(controls(true));
    stays_closed(&all, "deafened").await;
    Box::new(two.you).hang_up().await;
}

/// It came as it was being taken from you, and the media server sends it still. Nobody has
/// read of it yet, as on a busy computer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_aside_read_of_once_its_no_longer_for_you_is_silent() {
    let Some(two) = Two::in_a_call().await else {
        return;
    };
    // Of her only the aside.
    let me = two.ada.local_participant();
    for (sid, sound) in me.track_publications() {
        if sound.name() != asides::NAME {
            me.unpublish_track(&sid).await.unwrap();
        }
    }
    until("only the aside is left", || two.sounds().len() == 1).await;
    tokio::time::sleep(ON_ITS_WAY).await;
    let before = two.played.frames().len();

    let busy = two.you.own_volumes.held_up();
    two.aside_is_for_you(true);
    let aside = two.aside();
    until("it's here", || aside.is_subscribed()).await;
    unsaid(&aside, false);
    two.aside_is_for_you(false);
    // That it's gone is taken in at once, however busy the rest is.
    tokio::time::sleep(ON_ITS_WAY).await;
    drop(busy);
    tokio::time::sleep(SOME_LOOKS).await;
    assert_eq!(two.played.frames().len(), before, "it's heard");

    // And once it's for you after all, it is.
    two.aside_is_for_you(true);
    until("it's heard", || two.played.frames().len() > before + 20).await;
    Box::new(two.you).hang_up().await;
}

/// The SDK may attach a track that was given back meanwhile, and then says that it came.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_aside_that_comes_once_its_no_longer_for_you_is_not_said_to_have_come() {
    let Some(two) = Two::in_a_call().await else {
        return;
    };
    let mut events = two.you.room.subscribe();
    two.aside_is_for_you(true);
    let came = async {
        loop {
            let event = events.recv().await.expect("in the room");
            if let RoomEvent::TrackSubscribed { publication, .. } = &event
                && asides::is_aside(publication)
            {
                return event;
            }
        }
    };
    let came = tokio::time::timeout(T, came).await.expect("it comes");
    let RoomEvent::TrackSubscribed { track, .. } = &came else {
        unreachable!("it came");
    };
    let RemoteTrack::Audio(track) = track.clone() else {
        panic!("not a sound");
    };
    let aside = two.aside();
    two.aside_is_for_you(false);
    assert!(!aside.is_desired());

    let (say, said) = mpsc::unbounded_channel();
    let mut heard_of = silent_once_gone(Arc::downgrade(&two.you.room), said);
    let old = two.played.over(Box::new(Untouched));
    track.rtc_track().set_playout_processor(old);
    say.send(came).unwrap();
    // Her voice is said to have come: this one hasn't heard of it yet.
    let mut is_said = async || {
        loop {
            let event = heard_of.recv().await.expect("goes on");
            if let RoomEvent::TrackSubscribed { publication, .. } = event
                && publication.sid() == aside.sid()
            {
                return;
            }
        }
    };
    let said = tokio::time::timeout(SOME_LOOKS, is_said()).await;
    assert!(said.is_err(), "said to have come");

    // Wanted again and here, it's said at last.
    two.aside_is_for_you(true);
    let said = tokio::time::timeout(T, is_said()).await;
    said.expect("it's said to have come");
    Box::new(two.you).hang_up().await;
}
