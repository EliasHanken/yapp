//! Of the sound others send, you hear their voices, as loud as you chose from the first
//! moment, and nothing else unasked.
//! Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::time::Duration;

use livekit::webrtc::audio_source::RtcAudioSource;
use livekit::webrtc::native::playout_processing::OnlyProcessed;
use yapp_client_core::call::NoiseSuppression;
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;
use yapp_server::media::MediaBackend as _;
use yapp_server::media::livekit::LiveKit;

use super::reconnect_tests::{T, Turn, livekit, pass, placed_in, turn};
use super::*;
use crate::arriving::witness::{Witness, comes_without_a_word};
use crate::gate::Gated;
use crate::{Headless, Pace};

/// As quiet as nobody speaking: a tone's loudest sample is 8000.
const SILENT: u16 = 200;

/// Publishes a track of sound that says it's from `source`, and plays a steady tone in it
/// while the task goes on.
async fn sound_from(room: &Room, source: TrackSource) -> RoomResult<JoinHandle<()>> {
    tone_from(room, source, 440.0).await
}

/// As [`sound_from`], a tone at `hz`.
pub(super) async fn tone_from(
    room: &Room,
    source: TrackSource,
    hz: f64,
) -> RoomResult<JoinHandle<()>> {
    let sound = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let track = LocalAudioTrack::create_audio_track("tone", RtcAudioSource::Native(sound.clone()));
    let options = TrackPublishOptions {
        source,
        ..Default::default()
    };
    let me = room.local_participant();
    me.publish_track(LocalTrack::Audio(track), options).await?;
    let tone = Headless::tone(hz);
    Ok(headless::speak(sound, tone, Pace::Queued, Gated::passing()))
}

/// Everything the server lets anyone send.
const EVERYTHING: [MediaSource; 5] = [
    MediaSource::Microphone,
    MediaSource::ScreenShare,
    MediaSource::ScreenShareAudio,
    MediaSource::Camera,
    MediaSource::SecondScreen,
];

/// Someone in `channel` with a bare LiveKit client, who may send everything there is.
pub(super) async fn someone(media: &LiveKit, channel: ChannelId) -> Room {
    someone_who_may(media, channel, &EVERYTHING).await
}

async fn someone_who_may(media: &LiveKit, channel: ChannelId, send: &[MediaSource]) -> Room {
    let pass = pass(media, channel, send);
    let (room, _events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
        .await
        .unwrap();
    room
}

/// The app doesn't count on this, but it's what keeps such a track from everyone.
#[tokio::test(flavor = "multi_thread")]
async fn livekit_refuses_sound_that_says_its_a_picture_or_nothing() {
    let Some(media) = livekit() else { return };
    let all_but_a_second = &EVERYTHING[..4];
    let ada = someone_who_may(&media, ChannelId::new(), all_but_a_second).await;
    for (source, why) in [
        (TrackSource::Camera, "INVALID_REQUEST"),
        (TrackSource::Screenshare, "INVALID_REQUEST"),
        (TrackSource::Unknown, "NOT_ALLOWED"),
    ] {
        let refused = sound_from(&ada, source).await.err().map(|e| e.to_string());
        let as_expected = refused.as_ref().is_some_and(|e| e.contains(why));
        assert!(as_expected, "{source:?}: {refused:?}");
    }
    ada.close().await.ok();
}

/// A second screen names no source, so LiveKit lets whoever may send one send sound without a
/// source too. The server reads that as what nobody may send, and its check of the rooms takes
/// them out for it (`yapp_server::media::reconcile`).
#[tokio::test(flavor = "multi_thread")]
async fn sound_without_a_source_is_told_from_a_second_screen() {
    let Some(media) = livekit() else { return };
    let channel = ChannelId::new();
    let ada = someone(&media, channel).await;
    let tone = sound_from(&ada, TrackSource::Unknown).await.unwrap();
    let until = Instant::now() + T;
    let sends = loop {
        let there = media.in_room(&channel.to_string()).await.unwrap();
        let sends = there.into_iter().flat_map(|p| p.sends).collect::<Vec<_>>();
        if !sends.is_empty() {
            break sends;
        }
        assert!(Instant::now() < until, "it never came");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(sends, [MediaSource::Unknown]);
    tone.abort();
    ada.close().await.ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_microphones_sound_is_heard_unasked() {
    let _turn = turn().await;
    let Some(media) = livekit() else { return };
    let channel = ChannelId::new();
    let last = Arc::new(Mutex::new(None));
    let hear = {
        let last = last.clone();
        move |_: &str, samples: &[i16]| {
            if samples.iter().any(|s| s.unsigned_abs() > SILENT) {
                *last.lock().unwrap() = Some(Instant::now());
            }
        }
    };
    let quiet = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: Some(Arc::new(hear)),
        pace: Pace::default(),
    };
    let ada = someone(&media, channel).await;
    let of_a_share = sound_from(&ada, TrackSource::ScreenshareAudio).await;
    let of_nothing = sound_from(&ada, TrackSource::Unknown).await;
    let you = placed_in(channel, quiet).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let heard = last.lock().unwrap().is_some();

    let voice = sound_from(&ada, TrackSource::Microphone).await;
    let comes = async {
        while last.lock().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(T, comes).await.expect("a voice is");
    for tone in [of_a_share, of_nothing, voice] {
        tone.unwrap().abort();
    }
    Box::new(you.call).hang_up().await;
    ada.close().await.ok();
    assert!(
        !heard,
        "sound that is no voice, or of a share nobody opened"
    );
}

/// What the app itself sends is what it says, as the server reads it off LiveKit.
#[tokio::test(flavor = "multi_thread")]
async fn the_server_reads_an_apps_tracks_as_what_they_are() {
    let _turn = turn().await;
    let quiet = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    };
    let Some(you) = placed_in(ChannelId::new(), quiet).await else {
        return;
    };
    let call = &you.call;
    call.share(ShareSlot::First, ShareTarget::Screen(1), true)
        .await
        .unwrap();
    call.start_camera(CameraSetup::default()).await.unwrap();
    let all = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::Camera,
    ];
    let until = Instant::now() + T;
    loop {
        let there = you.media.in_room(&you.channel).await.unwrap();
        let sends = there.into_iter().flat_map(|p| p.sends).collect::<Vec<_>>();
        assert!(!sends.contains(&MediaSource::Unknown), "{sends:?}");
        if all.iter().all(|source| sends.contains(source)) {
            break;
        }
        assert!(Instant::now() < until, "only {sends:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Box::new(you.call).hang_up().await;
}

/// You in a call with someone, who may speak; what's played of them is seen.
struct Heard {
    _turn: Turn,
    ada: Room,
    you: LiveKitCall,
    played: Witness,
}

impl Heard {
    /// You chose `volume` for ada, or are deafened, before you came.
    async fn in_a_call(volume: PersonVolume, deafened: bool, speaks: bool) -> Option<Heard> {
        let turn = turn().await;
        let media = livekit()?;
        let channel = ChannelId::new();
        let ada = someone(&media, channel).await;
        if speaks {
            sound_from(&ada, TrackSource::Microphone).await.unwrap();
        }
        let engine = LiveKitEngine::headless(Headless {
            say: Arc::new(|_, samples| samples.fill(0)),
            hear: None,
            pace: Pace::default(),
        });
        let played = Witness::default();
        engine.voices.witnessed_by(played.clone());
        let identity = ada.local_participant().identity();
        let (you, _) = LiveKitCall::connect(
            engine,
            pass(&media, channel, &[MediaSource::Microphone]),
            controls(deafened),
            PersonVolumes::from([(identity.as_str().parse().unwrap(), volume)]),
            DeviceSelection::default(),
            CallEvents::channel().0,
        )
        .await
        .unwrap();
        Some(Heard {
            _turn: turn,
            ada,
            you,
            played,
        })
    }

    fn voice(&self) -> Option<RemoteTrackPublication> {
        let ada = self.ada.local_participant().identity();
        let theirs = self.you.room.remote_participants().remove(&ada)?;
        let mut all = theirs.track_publications().into_values();
        all.find(|track| track.source() == TrackSource::Microphone)
    }

    /// Something of ada is played, our processor on it, that hadn't come by now; how long
    /// that took.
    async fn is_heard(&self) -> Duration {
        let (from, before) = (Instant::now(), self.played.frames().len());
        while self.played.frames().len() < before + 20 {
            assert!(from.elapsed() < T, "not heard");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        from.elapsed()
    }

    async fn ends(self) {
        Box::new(self.you).hang_up().await;
        self.ada.close().await.ok();
    }
}

pub(super) fn controls(deafened: bool) -> CallControls {
    CallControls {
        send: false,
        deafened,
        noise_suppression: NoiseSuppression::Off,
        even_voices: false,
        quieter_shares: false,
        voice_places: false,
    }
}

/// However late we come to it, as on a busy machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_voice_is_silent_until_your_volume_is_on_it() {
    let Some(heard) = Heard::in_a_call(PersonVolume::new(10), false, false).await else {
        return;
    };
    let busy = heard.you.own_volumes.held_up();
    let silenced = OnlyProcessed::silenced();
    sound_from(&heard.ada, TrackSource::Microphone)
        .await
        .unwrap();
    let until = Instant::now() + T;
    let came = loop {
        assert!(Instant::now() < until, "it never came");
        if let Some(RemoteTrack::Audio(track)) = heard.voice().and_then(|voice| voice.track()) {
            let came = Arc::new(Mutex::new(0));
            let count = came.clone();
            let hear = move |_: &str, samples: &[i16]| {
                *count.lock().unwrap() +=
                    u64::from(samples.iter().any(|s| s.unsigned_abs() > SILENT));
            };
            let ear = headless::listen(track.rtc_track(), String::new(), Arc::new(hear));
            tokio::time::sleep(Duration::from_millis(300)).await;
            ear.abort();
            let came = *came.lock().unwrap();
            break came;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert!(came > 5, "only {came} frames");
    let silenced = OnlyProcessed::silenced() - silenced;
    assert!(
        silenced >= came,
        "{silenced} of {came} frames weren't played"
    );
    assert!(heard.played.frames().is_empty(), "ours isn't on it yet");

    drop(busy);
    heard.is_heard().await;
    heard.played.was_never_louder_than(10);
    heard.ends().await;
}

/// Also when they or you connect again, or their microphone comes back.
#[tokio::test(flavor = "multi_thread")]
async fn someone_muted_for_you_is_never_heard_nor_anyone_while_youre_deafened() {
    let loud = PersonVolume::default();
    for (volume, deafened) in [(loud.muted(true), false), (loud, true)] {
        let Some(heard) = Heard::in_a_call(volume, deafened, true).await else {
            return;
        };
        let while_it_comes = Duration::from_millis(1500);
        tokio::time::sleep(while_it_comes).await;
        let me = heard.ada.local_participant();
        for sid in me.track_publications().keys() {
            me.unpublish_track(sid).await.unwrap();
        }
        sound_from(&heard.ada, TrackSource::Microphone)
            .await
            .unwrap();
        tokio::time::sleep(while_it_comes).await;
        let full = livekit::SimulateScenario::FullReconnect;
        heard.you.room.simulate_scenario(full).await.unwrap();
        tokio::time::sleep(while_it_comes * 2).await;
        heard.played.was_never_louder_than(0);

        heard.you.apply(controls(false));
        let ada = heard.ada.local_participant().identity();
        heard.you.set_person_volume(ada.as_str(), loud);
        heard.is_heard().await;
        heard.ends().await;
    }
}

/// What is given back to be asked for anew is still theirs: they stay heard directly.
#[tokio::test(flavor = "multi_thread")]
async fn a_voice_given_back_for_a_moment_isnt_gone_but_one_taken_out_is() {
    let Some(heard) = Heard::in_a_call(PersonVolume::default(), false, true).await else {
        return;
    };
    heard.is_heard().await;
    let me = heard.ada.local_participant();
    let known = || heard.you.direct.knows_the_voice_of(me.identity().as_str());
    assert!(known());
    let voice = heard.voice().unwrap();
    voice.set_subscribed(false);
    let since = Instant::now();
    while voice.track().is_some() {
        assert!(since.elapsed() < T, "it was given back");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(known(), "it's in the room still");

    for sid in me.track_publications().keys() {
        me.unpublish_track(sid).await.unwrap();
    }
    let since = Instant::now();
    while known() {
        assert!(since.elapsed() < T, "it's out of the room");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    heard.ends().await;
}

/// The SDK says nothing of a track that takes the place of one just gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_voice_that_comes_without_a_word_is_heard_soon() {
    let Some(heard) = Heard::in_a_call(PersonVolume::default(), false, true).await else {
        return;
    };
    heard.is_heard().await;
    comes_without_a_word(&heard.voice().unwrap()).await;
    let after = heard.is_heard().await;
    println!("heard again after {after:?}");
    assert!(after < Duration::from_secs(5), "after {after:?}");
    heard.ends().await;
}

/// The connection drops between giving a voice back and asking for it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_voice_given_back_as_the_connection_drops_is_heard_after_it() {
    let Some(heard) = Heard::in_a_call(PersonVolume::default(), false, true).await else {
        return;
    };
    heard.is_heard().await;
    let voice = heard.voice().unwrap();
    comes_without_a_word(&voice).await;
    let began = Instant::now();
    while voice.is_desired() {
        assert!(began.elapsed() < T, "never given back");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let drops = livekit::SimulateScenario::SignalReconnect;
    heard.you.room.simulate_scenario(drops).await.unwrap();
    let after = heard.is_heard().await;
    println!("heard again after {after:?}");
    assert!(after < Duration::from_secs(8), "after {after:?}");
    heard.ends().await;
}
