//! The sound of someone's share, as you hear it: only while you have that share open,
//! whatever happens to the connection meanwhile. Sent here by a bare LiveKit client; an app
//! of ours sends only a drawn screen's, at the end. Against a real LiveKit; skipped unless one is running
//! (tests/calls.rs's header says how). No sound card: what's played goes to an ear.

use std::time::Duration;

use livekit::SimulateScenario;
use livekit::webrtc::audio_source::RtcAudioSource;
use yapp_client_core::call::{NoiseSuppression, ShareVolume};
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::LiveKit;

use super::reconnect_tests::{T, Turn, livekit, pass, turn};
use super::*;
use crate::capture::TestScreens;
use crate::noise::CaptureNoise;
use crate::{Headless, Pace, SAMPLE_RATE};

/// What the sharer's microphone says, and their share plays.
const VOICE: f64 = 440.0;
const SHARE: f64 = 1_000.0;
/// The share that takes its place.
const NEXT: f64 = 2_000.0;

/// A tone's loudest sample ([`Headless::tone`]).
const LOUDEST: f64 = 8_000.0;

/// Longer than what was sent before takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// The media server ends a track it pauses with a second of silent packets.
const LAST_PACKETS: Duration = Duration::from_millis(2_000);

/// The last tenth of a second somebody was heard, and when that was.
#[derive(Default)]
struct Ear(Mutex<(Vec<i16>, Option<Instant>)>);

impl Ear {
    fn hear(self: &Arc<Self>) -> Hear {
        let ear = self.clone();
        Arc::new(move |_, samples| {
            let mut heard = ear.0.lock().unwrap();
            heard.0.extend_from_slice(samples);
            let extra = heard.0.len().saturating_sub(SAMPLE_RATE as usize / 10);
            heard.0.drain(..extra);
            if samples.iter().any(|s| s.unsigned_abs() > 100) {
                heard.1 = Some(Instant::now());
            }
        })
    }

    /// The tone heard now, by how often it crosses zero, and how loud it is.
    fn tone(&self) -> (f64, f64) {
        let heard = self.0.lock().unwrap();
        let crossings = heard.0.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0));
        let peak = heard.0.iter().map(|s| s.unsigned_abs()).max();
        (crossings.count() as f64 * 5.0, f64::from(peak.unwrap_or(0)))
    }

    /// Comes to hear `hz` at `volume` percent of how loud it was sent.
    async fn comes_to_hear(&self, hz: f64, volume: f64) {
        let wanted = LOUDEST * volume / 100.0;
        let from = Instant::now();
        while from.elapsed() < T {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let recent = |at: Instant| at > from && at.elapsed() < Duration::from_millis(60);
            let heard = self.0.lock().unwrap().1.is_some_and(recent);
            let (tone, loud) = self.tone();
            if heard && (tone - hz).abs() < 40.0 && (loud / wanted - 1.0).abs() < 0.12 {
                return;
            }
        }
        panic!(
            "{hz} Hz at {volume} % ({wanted}) not heard, but {:?}",
            self.tone()
        );
    }

    /// Hears nothing for `long`, once what's on its way has played.
    async fn stays_quiet(&self, long: Duration, when: &str) {
        tokio::time::sleep(ON_ITS_WAY).await;
        let from = Instant::now();
        tokio::time::sleep(long).await;
        let last = self.0.lock().unwrap().1;
        assert!(!last.is_some_and(|at| at > from), "heard {when}");
    }
}

/// Someone in the room with a bare LiveKit client.
struct Sharer {
    room: Room,
    identity: String,
    tones: Vec<JoinHandle<()>>,
}

impl Sharer {
    async fn joins(media: &LiveKit, channel: ChannelId) -> Sharer {
        let sources = [MediaSource::Microphone, MediaSource::ScreenShareAudio];
        let pass = pass(media, channel, &sources);
        let (room, _events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
            .await
            .unwrap();
        let identity = room.local_participant().identity().to_string();
        Sharer {
            room,
            identity,
            tones: Vec::new(),
        }
    }

    /// Sends a tone from `source`.
    async fn sends(&mut self, source: TrackSource, hz: f64) {
        let sound = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
        let track =
            LocalAudioTrack::create_audio_track("tone", RtcAudioSource::Native(sound.clone()));
        let options = TrackPublishOptions {
            source,
            dtx: false,
            ..Default::default()
        };
        let me = self.room.local_participant();
        me.publish_track(LocalTrack::Audio(track), options)
            .await
            .unwrap();
        let (unchanged, _) = CaptureNoise::new(false);
        let tone = Headless::tone(hz);
        self.tones
            .push(headless::speak(sound, tone, Pace::Queued, unchanged));
    }

    async fn stops(&mut self, source: TrackSource) {
        let me = self.room.local_participant();
        for (sid, publication) in me.track_publications() {
            if publication.source() == source {
                me.unpublish_track(&sid).await.unwrap();
            }
        }
    }
}

impl Drop for Sharer {
    fn drop(&mut self) {
        self.tones.iter().for_each(JoinHandle::abort);
    }
}

/// You in a call, with someone whose share has sound.
struct Heard {
    _turn: Turn,
    media: LiveKit,
    channel: ChannelId,
    you: LiveKitCall,
    said: mpsc::UnboundedReceiver<CallEvent>,
    voices: Arc<Ear>,
    shares: Arc<Ear>,
    ada: Sharer,
}

fn controls(deafened: bool, even_voices: bool) -> CallControls {
    CallControls {
        send: false,
        deafened,
        noise_suppression: NoiseSuppression::Off,
        even_voices,
    }
}

impl Heard {
    /// `None` without a LiveKit. Whoever shares was sharing before you came if `first`.
    async fn in_a_call(first: bool, deafened: bool) -> Option<Heard> {
        let turn = turn().await;
        let media = livekit()?;
        let channel = ChannelId::new();
        let mut ada = Sharer::joins(&media, channel).await;
        if first {
            ada.sends(TrackSource::ScreenshareAudio, SHARE).await;
        }
        let (voices, shares) = (Arc::new(Ear::default()), Arc::new(Ear::default()));
        let engine = LiveKitEngine::headless(Headless {
            say: Arc::new(|_, samples| samples.fill(0)),
            hear: Some(voices.hear()),
            pace: Pace::default(),
        })
        .with_share_ear(shares.hear());
        let (events, said) = CallEvents::channel();
        let (you, _) = LiveKitCall::connect(
            engine,
            pass(&media, channel, &[MediaSource::Microphone]),
            controls(deafened, false),
            DeviceSelection::default(),
            events,
        )
        .await
        .unwrap();
        if !first {
            ada.sends(TrackSource::ScreenshareAudio, SHARE).await;
        }
        let heard = Heard {
            _turn: turn,
            media,
            channel,
            you,
            said,
            voices,
            shares,
            ada,
        };
        heard.sees_a_sound().await;
        Some(heard)
    }

    /// Wait until the call knows of the sound of ada's share.
    async fn sees_a_sound(&self) {
        let until = Instant::now() + T;
        while self.sound().is_none() {
            assert!(Instant::now() < until, "no sound published");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn sound(&self) -> Option<RemoteTrackPublication> {
        let people = self.you.room.remote_participants();
        let ada = people
            .values()
            .find(|p| p.identity().as_str() == self.ada.identity)?;
        let all = ada.track_publications();
        all.into_values().find(|p| is_share_sound(p.source()))
    }

    /// As client-core does: how loud, then the share.
    fn open(&self) {
        let volume = ShareVolume::FULL;
        self.you.set_share_volume(&self.ada.identity, volume);
        self.you.watch(&self.ada.identity, ShareFrames::new(|_| {}));
    }

    fn close(&self) {
        self.you.unwatch(&self.ada.identity);
    }

    /// The packets of sound that came so far, over all shares.
    async fn packets(&self) -> u64 {
        let ids: Vec<String> = (self.you.room.remote_participants().values())
            .flat_map(|p| p.track_publications().into_values())
            .filter(|p| is_share_sound(p.source()))
            .filter_map(|p| p.track().map(|t| t.rtc_track().id()))
            .collect();
        // One connection carries both ways, so what comes may be in either list.
        let stats = self.you.room.get_stats().await.unwrap();
        let all = stats.publisher_stats.iter().chain(&stats.subscriber_stats);
        let came = all.filter_map(|s| match s {
            RtcStats::InboundRtp(rtp) if ids.contains(&rtp.inbound.track_identifier) => {
                Some(rtp.received.packets_received)
            }
            _ => None,
        });
        came.sum()
    }

    /// The sound of a share is heard as `hz`, at `volume` percent, and that's what comes.
    async fn comes_to_hear(&self, hz: f64, volume: f64) {
        self.shares.comes_to_hear(hz, volume).await;
        let before = self.packets().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(self.packets().await > before, "counted as it comes");
    }

    /// Nothing of a share is heard, and nothing of it sent to you.
    async fn nothing_comes(&self, when: &str) {
        tokio::time::sleep(LAST_PACKETS).await;
        let before = self.packets().await;
        self.shares
            .stays_quiet(Duration::from_millis(1500), when)
            .await;
        assert_eq!(self.packets().await, before, "received {when}");
    }

    /// Past a reconnect of yours that starts everything anew, or only picks up again.
    async fn reconnects(&mut self, how: SimulateScenario) {
        while self.said.try_recv().is_ok() {}
        self.you.room.simulate_scenario(how).await.unwrap();
        let over =
            async { while !matches!(self.said.recv().await, Some(CallEvent::Reconnected)) {} };
        tokio::time::timeout(T, over).await.expect("back");
    }

    async fn ends(self) {
        Box::new(self.you).hang_up().await;
        self.ada.room.close().await.ok();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shares_sound_is_heard_only_while_you_have_it_open() {
    for first in [true, false] {
        let Some(heard) = Heard::in_a_call(first, false).await else {
            return;
        };
        heard.nothing_comes("before it was opened").await;
        assert!(!heard.sound().unwrap().is_desired(), "not even asked for");

        for _ in 0..3 {
            heard.open();
            heard.comes_to_hear(SHARE, 100.0).await;
            heard.close();
            heard.nothing_comes("after it was closed").await;
        }
        // Closed again before it came.
        heard.open();
        heard.close();
        heard.nothing_comes("opened and closed at once").await;
        heard.ends().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn deafened_you_hear_no_share_and_undeafening_opens_none() {
    let Some(heard) = Heard::in_a_call(true, true).await else {
        return;
    };
    heard.open();
    heard.nothing_comes("deafened as you joined").await;
    heard.you.apply(controls(false, false));
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.you.apply(controls(true, false));
    heard.nothing_comes("deafened").await;
    heard.close();
    heard.you.apply(controls(false, false));
    heard.nothing_comes("closed while deafened").await;
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shares_volume_and_its_sharers_voice_leave_each_other_alone() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.ada.sends(TrackSource::Microphone, VOICE).await;
    heard.open();
    for even in [false, true] {
        heard.you.apply(controls(false, even));
        for percent in [100, 30] {
            let volume = ShareVolume::new(percent);
            heard.you.set_share_volume(&heard.ada.identity, volume);
            heard.comes_to_hear(SHARE, f64::from(percent)).await;
            heard.voices.comes_to_hear(VOICE, 100.0).await;
        }
    }
    let ada = &heard.ada.identity;
    heard.you.set_share_volume(ada, ShareVolume::SILENT);
    heard.nothing_comes("turned all the way down").await;
    heard.voices.comes_to_hear(VOICE, 100.0).await;
    heard.close();
    heard.you.set_share_volume(ada, ShareVolume::FULL);
    heard.nothing_comes("turned up while closed").await;
    let measured = heard.you.stats().await.unwrap();
    assert_eq!(measured.people.len(), 1, "ada's voice: {measured:?}");
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_changes_nothing_about_which_shares_you_hear() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let ways = || {
        [
            SimulateScenario::FullReconnect,
            SimulateScenario::SignalReconnect,
        ]
    };
    for how in ways() {
        heard.reconnects(how).await;
        heard.sees_a_sound().await;
        heard.nothing_comes("never opened, after a reconnect").await;
    }
    for how in ways() {
        heard.open();
        heard.comes_to_hear(SHARE, 100.0).await;
        heard.reconnects(how).await;
        heard.comes_to_hear(SHARE, 100.0).await;
        heard.close();
        heard.reconnects(how).await;
        heard.sees_a_sound().await;
        heard.nothing_comes("closed, after a reconnect").await;
    }
    // Whoever shares, too: their sound is published anew.
    let theirs = SimulateScenario::FullReconnect;
    heard.ada.room.simulate_scenario(theirs).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    heard.sees_a_sound().await;
    heard.nothing_comes("closed, after their reconnect").await;
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn voices_come_back_after_every_reconnect_of_yours() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.ada.sends(TrackSource::Microphone, VOICE).await;
    heard.voices.comes_to_hear(VOICE, 100.0).await;
    for how in [
        SimulateScenario::FullReconnect,
        SimulateScenario::SignalReconnect,
        SimulateScenario::FullReconnect,
    ] {
        heard.reconnects(how).await;
        heard.voices.comes_to_hear(VOICE, 100.0).await;
    }
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sound_in_place_of_another_is_heard_only_if_the_share_is_open() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ada.stops(TrackSource::ScreenshareAudio).await;
    heard.ada.sends(TrackSource::ScreenshareAudio, NEXT).await;
    heard.comes_to_hear(NEXT, 100.0).await;
    heard.close();
    heard.ada.stops(TrackSource::ScreenshareAudio).await;
    heard.ada.sends(TrackSource::ScreenshareAudio, SHARE).await;
    heard.sees_a_sound().await;
    heard.nothing_comes("in place of one that was closed").await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sharer_who_went_to_another_room_and_back_isnt_heard_unasked() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    // Client-core closes the share as its sharer goes.
    let elsewhere = Sharer::joins(&heard.media, ChannelId::new()).await;
    let ada = std::mem::replace(&mut heard.ada, elsewhere);
    ada.room.close().await.unwrap();
    heard.you.unwatch(&ada.identity);
    heard.ada.sends(TrackSource::ScreenshareAudio, SHARE).await;
    let quiet = Duration::from_secs(1);
    heard.shares.stays_quiet(quiet, "from another room").await;

    let there = std::mem::replace(
        &mut heard.ada,
        Sharer::joins(&heard.media, heard.channel).await,
    );
    there.room.close().await.unwrap();
    heard.ada.sends(TrackSource::ScreenshareAudio, NEXT).await;
    heard.sees_a_sound().await;
    heard.nothing_comes("from someone new to the room").await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sound_of_a_share_lights_nobodys_ring() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    while let Ok(said) = heard.said.try_recv() {
        if let CallEvent::Speakers(speakers) = said {
            assert!(speakers.is_empty(), "{speakers:?}");
        }
    }
    // The same tone in a microphone does light it.
    heard.ada.sends(TrackSource::Microphone, VOICE).await;
    let lit = async {
        loop {
            match heard.said.recv().await {
                Some(CallEvent::Speakers(speakers)) if !speakers.is_empty() => return,
                _ => {}
            }
        }
    };
    tokio::time::timeout(T, lit)
        .await
        .expect("a voice lights it");
    heard.ends().await;
}

/// An app of ours in the room of `heard`, sharing the first drawn screen.
async fn shares_a_drawn_screen(
    heard: &Heard,
    sources: &[MediaSource],
) -> (LiveKitCall, mpsc::UnboundedReceiver<CallEvent>) {
    let engine = LiveKitEngine::headless(Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    })
    .with_screens(Arc::new(TestScreens::default()));
    let (events, said) = CallEvents::channel();
    let (bo, _) = LiveKitCall::connect(
        engine,
        pass(&heard.media, heard.channel, sources),
        controls(false, false),
        DeviceSelection::default(),
        events,
    )
    .await
    .unwrap();
    bo.share(ShareTarget::Screen(1)).await.unwrap();
    (bo, said)
}

fn sent_from(call: &LiveKitCall, source: TrackSource) -> bool {
    let all = call.room.local_participant().track_publications();
    all.values().any(|p| p.source() == source)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drawn_screens_tone_goes_with_the_share_and_ends_with_it() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let sources = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
    ];
    let (bo, mut said) = shares_a_drawn_screen(&heard, &sources).await;
    let quiet = Duration::from_secs(1);
    heard
        .shares
        .stays_quiet(quiet, "before it was opened")
        .await;

    let who = bo.room.local_participant().identity().to_string();
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard.you.watch(&who, ShareFrames::new(|_| {}));
    // A fifth as loud as a headless call's tone.
    heard.shares.comes_to_hear(330.0, 20.0).await;

    let how = SimulateScenario::FullReconnect;
    bo.room.simulate_scenario(how).await.unwrap();
    let back = async { while !matches!(said.recv().await, Some(CallEvent::Reconnected)) {} };
    tokio::time::timeout(T, back).await.expect("back");
    heard.shares.comes_to_hear(330.0, 20.0).await;

    bo.stop_sharing().await;
    assert!(!sent_from(&bo, TrackSource::Screenshare));
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio));
    heard
        .shares
        .stays_quiet(quiet, "after it was stopped")
        .await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// Somebody who may share, but not speak.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_takes_no_sound_gets_the_picture() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, _said) = shares_a_drawn_screen(&heard, &[MediaSource::ScreenShare]).await;
    assert!(sent_from(&bo, TrackSource::Screenshare));
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio));
    Box::new(bo).hang_up().await;
    heard.ends().await;
}
