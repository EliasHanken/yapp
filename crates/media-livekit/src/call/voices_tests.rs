//! Of the sound others send, you hear their voices, and nothing else unasked.
//! Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::time::Duration;

use livekit::webrtc::audio_source::RtcAudioSource;
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;
use yapp_server::media::MediaBackend as _;
use yapp_server::media::livekit::LiveKit;

use super::reconnect_tests::{T, livekit, pass, placed_in, turn};
use super::*;
use crate::gate::{Gate, Gated};
use crate::noise::CaptureNoise;
use crate::{Headless, Pace};

/// As quiet as nobody speaking: a tone's loudest sample is 8000.
const SILENT: u16 = 200;

/// Publishes a track of sound that says it's from `source`, and plays a steady tone in it
/// while the task goes on.
async fn sound_from(room: &Room, source: TrackSource) -> RoomResult<JoinHandle<()>> {
    let sound = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let track = LocalAudioTrack::create_audio_track("tone", RtcAudioSource::Native(sound.clone()));
    let options = TrackPublishOptions {
        source,
        ..Default::default()
    };
    let me = room.local_participant();
    me.publish_track(LocalTrack::Audio(track), options).await?;
    let (unchanged, _) = CaptureNoise::new(false);
    let tone = Headless::tone(440.0);
    let gate = Gate::default();
    gate.set_open(true);
    let processor = Gated::new(unchanged, gate);
    Ok(headless::speak(sound, tone, Pace::Queued, processor))
}

/// Someone in `channel` with a bare LiveKit client, who may send everything there is.
async fn someone(media: &LiveKit, channel: ChannelId) -> Room {
    let everything = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
        MediaSource::Camera,
    ];
    let pass = pass(media, channel, &everything);
    let (room, _events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
        .await
        .unwrap();
    room
}

/// The app doesn't count on this, but it's what keeps such a track from everyone.
#[tokio::test(flavor = "multi_thread")]
async fn livekit_refuses_sound_that_says_its_a_picture_or_nothing() {
    let Some(media) = livekit() else { return };
    let ada = someone(&media, ChannelId::new()).await;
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
    for tone in [of_a_share, voice] {
        tone.unwrap().abort();
    }
    Box::new(you.call).hang_up().await;
    ada.close().await.ok();
    assert!(!heard, "the sound of a share nobody opened");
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
    call.share(ShareTarget::Screen(1)).await.unwrap();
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
