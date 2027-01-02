//! The sound of someone's share, as you hear it: only while you have that share open,
//! whatever happens to the connection meanwhile. Sent here by a bare LiveKit client, and at
//! the end by an app of ours, for a drawn screen. Against a real LiveKit; skipped unless one is running
//! (tests/calls.rs's header says how). No sound card: what's played goes to an ear.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use livekit::SimulateScenario;
use livekit::webrtc::audio_source::RtcAudioSource;
use livekit::webrtc::native::playout_processing::OnlyProcessed;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yapp_client_core::call::{
    NoiseSuppression, ShareSoundState, ShareSupport, ShareVolume, SoundOf,
};
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::LiveKit;
use yapp_server::media::{MaySend, MediaBackend as _, Occupant};

use super::reconnect_tests::{T, Turn, livekit, pass, turn};
use super::*;
use crate::arriving::witness::{Frame, Witness, comes_without_a_word, loudest, unsaid};
use crate::capture::test_screens::Tone;
use crate::capture::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, ShareSound, SoundOut,
    SoundSource, TestScreens,
};
use crate::gate::Gated;
use crate::headless::Say;
use crate::share::watch::tracks_of;
use crate::{Headless, Pace, SAMPLE_RATE};

mod only_sound;

/// What the sharer's microphone says, and their share plays.
const VOICE: f64 = 440.0;
const SHARE: f64 = 1_000.0;
/// The share that takes its place.
const NEXT: f64 = 2_000.0;
/// The tone of a drawn screen, and how loud its left side is, in percent of ada's: the right
/// one is half that.
pub(super) const DRAWN: f64 = 330.0;
pub(super) const DRAWN_AT: f64 = 20.0;

/// A tone's loudest sample ([`Headless::tone`]).
const LOUDEST: f64 = 8_000.0;

/// Longer than what was sent before takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// The media server ends a track it pauses with a second of silent packets.
const LAST_PACKETS: Duration = Duration::from_millis(2_000);

/// The frames that aren't silent, as they come, past anything of ours.
struct Outside {
    frames: Arc<Mutex<Vec<Vec<i16>>>>,
    /// The frames that weren't played for want of our processor, before.
    silenced: u64,
}

impl Outside {
    fn came(&self) -> usize {
        self.frames.lock().unwrap().len()
    }

    fn silenced(&self) -> usize {
        (OnlyProcessed::silenced() - self.silenced) as usize
    }
}

/// What somebody hears.
#[derive(Default)]
pub(super) struct Ear(Mutex<Audio>);

#[derive(Default)]
struct Audio {
    /// The last tenth of a second.
    last: Vec<i16>,
    /// When it last wasn't silent.
    loud: Option<Instant>,
}

impl Ear {
    fn hear(self: &Arc<Self>) -> Hear {
        let ear = self.clone();
        Arc::new(move |_, samples| {
            let now = Instant::now();
            let mut heard = ear.0.lock().unwrap();
            heard.last.extend_from_slice(samples);
            let extra = heard.last.len().saturating_sub(SAMPLE_RATE as usize / 10);
            heard.last.drain(..extra);
            if samples.iter().any(|s| s.unsigned_abs() > 100) {
                heard.loud = Some(now);
            }
        })
    }

    pub(super) fn last_loud(&self) -> Option<Instant> {
        self.0.lock().unwrap().loud
    }

    /// The tone heard now, by how often it crosses zero, and how loud it is.
    fn tone(&self) -> (f64, f64) {
        let heard = self.0.lock().unwrap();
        let crossings = heard.last.windows(2);
        let crossings = crossings.filter(|w| (w[0] < 0) != (w[1] < 0));
        let peak = heard.last.iter().map(|s| s.unsigned_abs()).max();
        (crossings.count() as f64 * 5.0, f64::from(peak.unwrap_or(0)))
    }

    /// Comes to hear `hz` at `volume` percent of how loud it was sent.
    pub(super) async fn comes_to_hear(&self, hz: f64, volume: f64) {
        let wanted = LOUDEST * volume / 100.0;
        let from = Instant::now();
        while from.elapsed() < T {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let recent = |at: Instant| at > from && at.elapsed() < Duration::from_millis(60);
            let heard = self.last_loud().is_some_and(recent);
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

    /// Hears nothing for `long`, once what's on its way has played: however long a busy
    /// machine takes for that, but it ends.
    async fn stays_quiet(&self, long: Duration, when: &str) {
        tokio::time::sleep(ON_ITS_WAY).await;
        let until = Instant::now() + T;
        while self.last_loud().is_some_and(|at| at.elapsed() < ON_ITS_WAY) {
            assert!(Instant::now() < until, "heard on and on {when}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let from = Instant::now();
        tokio::time::sleep(long).await;
        assert!(
            !self.last_loud().is_some_and(|at| at > from),
            "heard {when}"
        );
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
        self.says(source, Headless::tone(hz)).await;
    }

    /// Sends what `say` says from `source`.
    async fn says(&mut self, source: TrackSource, say: Say) {
        self.says_as("tone", source, say, Pace::Queued).await;
    }

    /// Sends a tone as a screen's sound, on a track of that name.
    async fn shares_as(&mut self, name: &str, hz: f64) {
        let tone = Headless::tone(hz);
        self.says_as(name, TrackSource::ScreenshareAudio, tone, Pace::Queued)
            .await;
    }

    async fn says_as(&mut self, name: &str, source: TrackSource, say: Say, pace: Pace) {
        let options = AudioSourceOptions::default();
        let sound = NativeAudioSource::new(options, SAMPLE_RATE, 1, pace.queue_ms());
        let track =
            LocalAudioTrack::create_audio_track(name, RtcAudioSource::Native(sound.clone()));
        let options = TrackPublishOptions {
            source,
            dtx: false,
            ..Default::default()
        };
        let me = self.room.local_participant();
        me.publish_track(LocalTrack::Audio(track), options)
            .await
            .unwrap();
        self.tones
            .push(headless::speak(sound, say, pace, Gated::passing()));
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
pub(super) struct Heard {
    _turn: Turn,
    pub(super) media: LiveKit,
    pub(super) channel: ChannelId,
    pub(super) you: LiveKitCall,
    said: mpsc::UnboundedReceiver<CallEvent>,
    voices: Arc<Ear>,
    pub(super) shares: Arc<Ear>,
    /// What of ada's share came, and what was played of it.
    witness: Witness,
    ada: Sharer,
}

fn controls(deafened: bool, even_voices: bool) -> CallControls {
    CallControls {
        send: false,
        deafened,
        noise_suppression: NoiseSuppression::Off,
        even_voices,
        quieter_shares: false,
        voice_places: false,
    }
}

impl Heard {
    /// `None` without a LiveKit. Whoever shares was sharing before you came if `first`.
    pub(super) async fn in_a_call(first: bool, deafened: bool) -> Option<Heard> {
        Self::in_a_call_with("tone", first, deafened).await
    }

    /// As [`in_a_call`](Self::in_a_call), with the sound on a track of that `name`.
    async fn in_a_call_with(name: &str, first: bool, deafened: bool) -> Option<Heard> {
        let turn = turn().await;
        let media = livekit()?;
        let channel = ChannelId::new();
        let mut ada = Sharer::joins(&media, channel).await;
        if first {
            ada.shares_as(name, SHARE).await;
        }
        let (voices, shares) = (Arc::new(Ear::default()), Arc::new(Ear::default()));
        let witness = Witness::default();
        let engine = LiveKitEngine::headless(Headless {
            say: Arc::new(|_, samples| samples.fill(0)),
            hear: Some(voices.hear()),
            pace: Pace::default(),
        })
        .with_share_ear(shares.hear())
        .with_share_witness(witness.clone());
        let (events, said) = CallEvents::channel();
        let (you, _) = LiveKitCall::connect(
            engine,
            pass(&media, channel, &[MediaSource::Microphone]),
            controls(deafened, false),
            PersonVolumes::new(),
            DeviceSelection::default(),
            events,
        )
        .await
        .unwrap();
        if !first {
            ada.shares_as(name, SHARE).await;
        }
        let heard = Heard {
            _turn: turn,
            media,
            channel,
            you,
            said,
            voices,
            shares,
            witness,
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
        self.you.watch(
            &self.ada.identity,
            ShareSlot::First,
            ShareFrames::new(|_| {}),
        );
    }

    fn close(&self) {
        self.you.unwatch(&self.ada.identity, ShareSlot::First);
    }

    /// The packets of sound that came so far, over all shares.
    async fn packets(&self) -> u64 {
        self.packets_of(|_, _| true).await
    }

    /// Of the shares' sounds that are `counted`, by who sends them and the track's name.
    async fn packets_of(&self, counted: impl Fn(&str, &str) -> bool) -> u64 {
        let ids: Vec<String> = (self.you.room.remote_participants().values())
            .flat_map(|who| {
                let theirs = who.track_publications().into_values();
                theirs.map(|p| (who.identity().to_string(), p))
            })
            .filter(|(who, p)| is_share_sound(p.source()) && counted(who, &p.name()))
            .map(|(_, p)| p)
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

    /// Gets the frames of ada's share from a moment after the first.
    fn outside(&self) -> Outside {
        let outside = Outside {
            frames: Arc::default(),
            silenced: OnlyProcessed::silenced(),
        };
        let (frames, room, ada) = (
            outside.frames.clone(),
            self.you.room.clone(),
            self.ada.identity.clone(),
        );
        let hear: Hear = Arc::new(move |_, frame| {
            if loudest(frame) > 100 {
                frames.lock().unwrap().push(frame.to_vec());
            }
        });
        tokio::spawn(async move {
            let track = loop {
                let sounds = tracks_of(&room, &ada, TrackSource::ScreenshareAudio);
                match sounds.first().and_then(RemoteTrackPublication::track) {
                    Some(RemoteTrack::Audio(track)) => break track,
                    _ => tokio::time::sleep(Duration::from_millis(1)).await,
                }
            };
            headless::listen(track.rtc_track(), ada, hear).await.ok();
        });
        outside
    }

    /// Each frame `outside` got was in our processor's hands, or not played at all.
    fn nothing_went_past_us(&self, outside: &Outside) {
        let ours = self.witness.frames();
        let past_us = |came: &&Vec<i16>| !ours.iter().any(|frame| frame.came == **came);
        let past_us = outside
            .frames
            .lock()
            .unwrap()
            .iter()
            .filter(past_us)
            .count();
        let silenced = outside.silenced();
        assert!(
            past_us <= silenced,
            "{past_us} past us, only {silenced} silenced"
        );
    }

    /// Asks for the sound of ada's share so that it never comes: the SDK takes it as asked
    /// for, and the server never hears of it. In the app that's when a "no" from before gets
    /// there after it.
    async fn asks_in_vain(&self) {
        unsaid(&self.sound().unwrap(), true);
        self.nothing_comes("asked for in vain").await;
    }

    /// How many packets came once no more do: a busy media server is late to end a track.
    async fn last_packets(&self, when: &str) -> u64 {
        let until = Instant::now() + T;
        let mut before = self.packets().await;
        loop {
            tokio::time::sleep(ON_ITS_WAY).await;
            let now = self.packets().await;
            if now == before {
                return now;
            }
            assert!(Instant::now() < until, "received on and on {when}");
            before = now;
        }
    }

    /// Nothing of a share is heard, and nothing of it sent to you.
    async fn nothing_comes(&self, when: &str) {
        tokio::time::sleep(LAST_PACKETS).await;
        let before = self.last_packets(when).await;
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

    /// From now on `call`, in the same room, may send `sources` alone.
    async fn lets_send(&self, call: &LiveKitCall, sources: &[MediaSource]) {
        let who = Occupant {
            room: self.channel.to_string(),
            identity: call.room.local_participant().identity().to_string(),
        };
        let may = MaySend {
            sources: sources.to_vec(),
            data: false,
        };
        let there = self.media.restrict(&who, &may).await.unwrap();
        assert!(there.is_some(), "in the room");
    }

    pub(super) async fn ends(self) {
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
        heard.ends().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_closed_before_its_sound_came_is_never_heard() {
    for _ in 0..3 {
        let Some(heard) = Heard::in_a_call(true, false).await else {
            return;
        };
        heard.open();
        heard.close();
        heard.nothing_comes("opened and closed at once").await;
        heard.witness.was_never_louder_than(0);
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
    assert!(!heard.sound().unwrap().is_desired(), "not even asked for");
    assert!(heard.witness.frames().is_empty(), "it never came");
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

/// As when a headset stops giving sound: their share goes on, so they are still there.
#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_that_gives_nothing_stops_the_voice_and_not_what_else_comes() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    // As a real one hands it over: a queue would go on with silence by itself.
    let (from, voice) = (TrackSource::Microphone, Headless::tone(VOICE));
    heard.ada.says_as("mic", from, voice, Pace::Live).await;
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.voices.comes_to_hear(VOICE, 100.0).await;
    heard.ada.tones.pop().expect("her voice").abort();
    tokio::time::sleep(LAST_PACKETS).await;
    let before = heard.you.stats().await.unwrap().people;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let after = heard.you.stats().await.unwrap().people;
    let ([was], [is]) = (&before[..], &after[..]) else {
        panic!("only ada: {before:?}, {after:?}");
    };
    assert!(is.voice.is_some(), "it should come: {is:?}");
    assert_eq!(is.voice, was.voice, "it doesn't");
    assert!(is.besides_voice > was.besides_voice, "{was:?}, {is:?}");
    heard.ends().await;
}

/// Someone who talks on and on, in made-up words of 0.3 s: louder than any tone here.
fn talking() -> Say {
    Arc::new(|n, frame| {
        let is_word = n % 45 < 30;
        for (i, sample) in frame.iter_mut().enumerate() {
            let at = (n * frame_len() + i as u64) as f64 / f64::from(SAMPLE_RATE);
            let turn = std::f64::consts::TAU * 130.0 * at;
            let vowel: f64 = (1..5).map(|h| (turn * f64::from(h)).sin()).sum();
            *sample = if is_word { (vowel * 5_000.0) as i16 } else { 0 };
        }
    })
}

fn frame_len() -> u64 {
    crate::headless::SAMPLES_PER_FRAME as u64
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_is_a_quarter_as_loud_while_someone_you_hear_talks() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let quieter = |deafened, quieter_shares| CallControls {
        quieter_shares,
        ..controls(deafened, false)
    };
    let ada = heard.ada.identity.clone();
    heard.you.apply(quieter(false, true));
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ada.says(TrackSource::Microphone, talking()).await;
    heard.comes_to_hear(SHARE, 25.1).await;
    // Your own volume for the share stands, and it's a quarter of that.
    heard.you.set_share_volume(&ada, ShareVolume::new(50));
    heard.comes_to_hear(SHARE, 12.6).await;
    heard.you.set_share_volume(&ada, ShareVolume::FULL);
    heard.comes_to_hear(SHARE, 25.1).await;

    let whoever = PersonVolume::default();
    heard.you.set_person_volume(&ada, whoever.muted(true));
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.you.set_person_volume(&ada, whoever);
    heard.comes_to_hear(SHARE, 25.1).await;
    heard.you.apply(quieter(false, false));
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.you.apply(quieter(false, true));
    heard.comes_to_hear(SHARE, 25.1).await;

    // Whoever talks opens nothing that's closed.
    heard.you.apply(quieter(true, true));
    heard.nothing_comes("deafened while they talk").await;
    heard.you.apply(quieter(false, true));
    heard.comes_to_hear(SHARE, 25.1).await;
    heard.close();
    heard.nothing_comes("closed while they talk").await;
    heard.open();
    heard.comes_to_hear(SHARE, 25.1).await;

    // In the middle of a word.
    heard.ada.stops(TrackSource::Microphone).await;
    heard.comes_to_hear(SHARE, 100.0).await;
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
    heard.you.unwatch(&ada.identity, ShareSlot::First);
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

/// Until the call says its share's sound is `wanted`.
async fn said_of_sound(said: &mut mpsc::UnboundedReceiver<CallEvent>, wanted: ShareSoundState) {
    let mut heard = Vec::new();
    let until = async {
        while let Some(event) = said.recv().await {
            if let CallEvent::ShareSound(state) = event {
                if state == wanted {
                    return;
                }
                heard.push(state);
            }
        }
    };
    let said = tokio::time::timeout(T, until).await;
    said.unwrap_or_else(|_| panic!("{wanted:?} never said, only {heard:?}"));
}

/// An app of ours in the room of `heard`, sharing the first drawn screen and its sound.
async fn shares_a_drawn_screen(
    heard: &Heard,
    sources: &[MediaSource],
) -> (LiveKitCall, mpsc::UnboundedReceiver<CallEvent>) {
    shares_through(heard, sources, None).await
}

/// As [`shares_a_drawn_screen`], with LiveKit's signalling at `url`.
pub(super) async fn shares_through(
    heard: &Heard,
    sources: &[MediaSource],
    url: Option<&str>,
) -> (LiveKitCall, mpsc::UnboundedReceiver<CallEvent>) {
    let (bo, said) = joins(heard, sources, url).await;
    let started = bo
        .share(ShareSlot::First, ShareTarget::Screen(1), true)
        .await
        .unwrap();
    assert_eq!(started.sound, Some(SoundOf::Computer));
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio), "not asked");
    bo.share_sound(true, 0);
    (bo, said)
}

/// An app of ours in the room of `heard`, with what is drawn to share.
async fn joins(
    heard: &Heard,
    sources: &[MediaSource],
    url: Option<&str>,
) -> (LiveKitCall, mpsc::UnboundedReceiver<CallEvent>) {
    let mut pass = pass(&heard.media, heard.channel, sources);
    if let Some(url) = url {
        pass.url = url.to_owned();
    }
    let engine = LiveKitEngine::headless(Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    })
    .with_screens(Arc::new(TestScreens::default()));
    let (events, said) = CallEvents::channel();
    let (bo, _) = LiveKitCall::connect(
        engine,
        pass,
        controls(false, false),
        PersonVolumes::new(),
        DeviceSelection::default(),
        events,
    )
    .await
    .unwrap();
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
    let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
    said_of_sound(&mut said, ShareSoundState::On).await;
    let quiet = Duration::from_secs(1);
    heard
        .shares
        .stays_quiet(quiet, "before it was opened")
        .await;

    let who = bo.room.local_participant().identity().to_string();
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    // A fifth as loud as a headless call's tone.
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;

    let how = SimulateScenario::FullReconnect;
    bo.room.simulate_scenario(how).await.unwrap();
    let back = async { while !matches!(said.recv().await, Some(CallEvent::Reconnected)) {} };
    tokio::time::timeout(T, back).await.expect("back");
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;

    bo.stop_sharing(ShareSlot::First).await;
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
    let (bo, mut said) = shares_a_drawn_screen(&heard, &[MediaSource::ScreenShare]).await;
    said_of_sound(&mut said, ShareSoundState::NotAllowed).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(sent_from(&bo, TrackSource::Screenshare));
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio));
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// What someone sharing may send while they're muted for everyone, and otherwise.
pub(super) const MUTED: [MediaSource; 1] = [MediaSource::ScreenShare];
pub(super) const SHARING: [MediaSource; 3] = [
    MediaSource::Microphone,
    MediaSource::ScreenShare,
    MediaSource::ScreenShareAudio,
];

/// A mute for everyone takes the sound of a share too. When it's over, that comes back as
/// the microphone does, if the share is still on.
#[tokio::test(flavor = "multi_thread")]
async fn a_right_to_speak_given_back_brings_your_shares_sound_back() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    // The first mute is from before the share.
    let (bo, mut said) = shares_a_drawn_screen(&heard, &MUTED).await;
    let who = bo.room.local_participant().identity().to_string();
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    let quiet = Duration::from_secs(1);
    for _ in 0..2 {
        said_of_sound(&mut said, ShareSoundState::NotAllowed).await;
        heard.shares.stays_quiet(quiet, "while muted").await;
        assert!(sent_from(&bo, TrackSource::Screenshare), "the picture");
        heard.lets_send(&bo, &SHARING).await;
        said_of_sound(&mut said, ShareSoundState::On).await;
        heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
        heard.lets_send(&bo, &MUTED).await;
    }
    heard.shares.stays_quiet(quiet, "muted again").await;
    bo.stop_sharing(ShareSlot::First).await;
    heard.lets_send(&bo, &SHARING).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio), "stopped");
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// Our server's word is enough, also where the media server would still take it.
#[tokio::test(flavor = "multi_thread")]
async fn held_back_by_our_server_your_shares_sound_goes_out_until_its_over() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
    let who = bo.room.local_participant().identity().to_string();
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    bo.hold_back(true);
    said_of_sound(&mut said, ShareSoundState::NotAllowed).await;
    let quiet = Duration::from_secs(1);
    heard.shares.stays_quiet(quiet, "while held back").await;
    // Whatever the media server gives back, and whatever is pressed.
    heard.lets_send(&bo, &MUTED).await;
    heard.lets_send(&bo, &SHARING).await;
    bo.share_sound(false, 0);
    bo.share_sound(true, 0);
    heard.shares.stays_quiet(quiet, "still held back").await;
    assert!(sent_from(&bo, TrackSource::Screenshare), "the picture");
    bo.hold_back(false);
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// The connection starts anew while muted.
#[tokio::test(flavor = "multi_thread")]
async fn your_shares_sound_comes_back_after_a_reconnect_and_a_mute() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
    let who = bo.room.local_participant().identity().to_string();
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    heard.lets_send(&bo, &MUTED).await;
    // Out of the room before the reconnect begins; a mute in the middle of one is
    // `held_rights_tests`'s.
    said_of_sound(&mut said, ShareSoundState::NotAllowed).await;
    let from = Instant::now();
    while sent_from(&bo, TrackSource::ScreenshareAudio) {
        assert!(from.elapsed() < T, "never taken out");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let how = SimulateScenario::SignalReconnect;
    bo.room.simulate_scenario(how).await.unwrap();
    let back = async { while !matches!(said.recv().await, Some(CallEvent::Reconnected)) {} };
    tokio::time::timeout(T, back).await.expect("back");
    let quiet = Duration::from_secs(1);
    heard.shares.stays_quiet(quiet, "while muted").await;
    heard.lets_send(&bo, &SHARING).await;
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// Your no counts after the moderator's too.
#[tokio::test(flavor = "multi_thread")]
async fn a_sound_turned_off_while_muted_stays_off_once_you_may_speak_again() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
    said_of_sound(&mut said, ShareSoundState::On).await;
    heard.lets_send(&bo, &MUTED).await;
    said_of_sound(&mut said, ShareSoundState::NotAllowed).await;
    bo.share_sound(false, 0);
    said_of_sound(&mut said, ShareSoundState::Off).await;
    heard.lets_send(&bo, &SHARING).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio));
    assert!(sent_from(&bo, TrackSource::Screenshare), "the picture");
    // And it can still be turned on.
    bo.share_sound(true, 0);
    said_of_sound(&mut said, ShareSoundState::On).await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// The SDK couldn't publish the picture anew: whether or not the sound came back by itself,
/// it isn't sent on while the share is taken down.
#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_that_loses_the_picture_ends_the_sound_with_it() {
    use TrackSource::{Screenshare, ScreenshareAudio};
    for lost in [&[Screenshare][..], &[Screenshare, ScreenshareAudio]] {
        let Some(heard) = Heard::in_a_call(true, false).await else {
            return;
        };
        let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
        said_of_sound(&mut said, ShareSoundState::On).await;
        // As if it couldn't: out of the room behind the call's back.
        let me = bo.room.local_participant();
        for (sid, publication) in me.track_publications() {
            if lost.contains(&publication.source()) {
                me.unpublish_track(&sid).await.unwrap();
            }
        }
        let how = SimulateScenario::FullReconnect;
        bo.room.simulate_scenario(how).await.unwrap();
        let ended =
            async { while !matches!(said.recv().await, Some(CallEvent::ShareEnded(..))) {} };
        tokio::time::timeout(T, ended).await.expect("said");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!sent_from(&bo, ScreenshareAudio), "without {lost:?}");
        while let Ok(event) = said.try_recv() {
            let on = matches!(event, CallEvent::ShareSound(ShareSoundState::On));
            assert!(!on, "without {lost:?}");
        }
        Box::new(bo).hang_up().await;
        heard.ends().await;
    }
}

/// Music in stereo, and as good as it was sent, while the call goes on beside it.
#[tokio::test(flavor = "multi_thread")]
async fn a_shares_sound_arrives_in_stereo_without_the_calls_own_voices() {
    let Some(mut heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    // Ada talks: bo hears her in the call, and none of it may go out with bo's share.
    heard.ada.sends(TrackSource::Microphone, VOICE).await;
    let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
    let who = bo.room.local_participant().identity().to_string();
    said_of_sound(&mut said, ShareSoundState::On).await;
    let until = Instant::now() + T;
    while heard.voices.last_loud().is_none() {
        assert!(Instant::now() < until, "ada isn't heard");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(LAST_PACKETS).await;
    assert!(heard.witness.frames().is_empty(), "only for who watches");

    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    let before = heard.witness.frames().len();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let frames = heard.witness.frames().split_off(before + 50);
    assert!(frames.len() > 100, "it goes on");
    let side = |of: fn(&Frame) -> &Vec<i16>| -> Vec<f64> {
        let samples = frames.iter().flat_map(|frame| of(frame).iter());
        samples.map(|s| f64::from(*s)).collect()
    };
    let (left, right) = (side(|f| &f.came), side(|f| &f.right));
    let peak = |side: &[f64]| side.iter().fold(0.0_f64, |most, s| most.max(s.abs()));
    let halved = peak(&right) / peak(&left);
    println!("left {}, right {}", peak(&left), peak(&right));
    assert!((halved - 0.5).abs() < 0.05, "right against left: {halved}");
    // A voice sent along would stand out: that much of 440 Hz against what 330 Hz has.
    let (voice, tone) = (strength(&left, VOICE), strength(&left, DRAWN));
    assert!(
        voice < tone / 100.0,
        "{voice} of the voice, {tone} of the share"
    );
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// How much of `hz` is in `samples`.
fn strength(samples: &[f64], hz: f64) -> f64 {
    let step = std::f64::consts::TAU * hz / f64::from(SAMPLE_RATE);
    let (sin, cos) = (samples.iter().enumerate()).fold((0.0, 0.0), |(sin, cos), (n, sample)| {
        let at = step * n as f64;
        (sin + sample * at.sin(), cos + sample * at.cos())
    });
    f64::hypot(sin, cos) / samples.len() as f64
}

/// Someone who opened the share hears it only while its sharer has the sound on, and sees it
/// all along.
#[tokio::test(flavor = "multi_thread")]
async fn a_shares_sound_is_turned_on_and_off_without_the_picture() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
    let who = bo.room.local_participant().identity().to_string();
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    let quiet = Duration::from_secs(1);
    for _ in 0..2 {
        said_of_sound(&mut said, ShareSoundState::On).await;
        heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
        bo.share_sound(false, 0);
        said_of_sound(&mut said, ShareSoundState::Off).await;
        heard.shares.stays_quiet(quiet, "turned off").await;
        assert!(!sent_from(&bo, TrackSource::ScreenshareAudio));
        assert!(sent_from(&bo, TrackSource::Screenshare), "the picture");
        bo.share_sound(true, 0);
    }
    // Off and on in one go: the last one counts.
    for _ in 0..3 {
        bo.share_sound(false, 0);
        bo.share_sound(true, 0);
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    // Another share starts without.
    bo.share(ShareSlot::First, ShareTarget::Screen(2), true)
        .await
        .unwrap();
    heard.shares.stays_quiet(quiet, "of another share").await;
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio));
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_turned_all_the_way_down_isnt_even_asked_for() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let ada = &heard.ada.identity;
    heard.you.set_share_volume(ada, ShareVolume::SILENT);
    heard
        .you
        .watch(ada, ShareSlot::First, ShareFrames::new(|_| {}));
    heard.nothing_comes("turned all the way down").await;
    assert!(!heard.sound().unwrap().is_desired());
    assert!(heard.witness.frames().is_empty(), "it never came");
    heard.you.set_share_volume(ada, ShareVolume::FULL);
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ends().await;
}

/// Also when we come to it late, as on a busy machine: until then none of it is played.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn your_volume_is_on_a_sound_from_its_first_frame() {
    for busy in [true, false, true, false] {
        let Some(heard) = Heard::in_a_call(true, false).await else {
            return;
        };
        let outside = heard.outside();
        let ada = &heard.ada.identity;
        heard.you.set_share_volume(ada, ShareVolume::new(10));
        heard
            .you
            .watch(ada, ShareSlot::First, ShareFrames::new(|_| {}));
        if busy {
            let held_up = heard.you.share_sounds.held_up();
            let until = Instant::now() + T;
            while outside.came() < 5 {
                assert!(Instant::now() < until, "it never came");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(heard.witness.frames().is_empty(), "ours isn't on it yet");
            drop(held_up);
        }
        heard.comes_to_hear(SHARE, 10.0).await;
        heard.witness.was_never_louder_than(10);
        heard.nothing_went_past_us(&outside);
        heard.ends().await;
    }
}

/// The SDK says nothing of a track that takes the place of one just gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_sound_that_comes_without_a_word_is_heard_soon() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    comes_without_a_word(&heard.sound().unwrap()).await;
    let (from, before) = (Instant::now(), heard.witness.frames().len());
    while heard.witness.frames().len() < before + 20 {
        assert!(from.elapsed() < Duration::from_secs(5), "not heard again");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sound_that_never_came_is_asked_for_again_as_you_open_the_share() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.asks_in_vain().await;
    assert!(heard.sound().unwrap().is_desired(), "taken as asked for");
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ends().await;
}

/// The SDK tells the media server of each change in a task of its own: of two close
/// together, the older may arrive last.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_closed_and_opened_fast_ends_as_you_left_it() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    heard.open();
    heard.comes_to_hear(SHARE, 100.0).await;
    for round in 0..12 {
        // From closed at once, to closed for longer than it takes to fade.
        let pause = Duration::from_millis(round % 4 * 45);
        for _ in 0..3 {
            heard.close();
            tokio::time::sleep(pause).await;
            heard.open();
            tokio::time::sleep(pause).await;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        heard.comes_to_hear(SHARE, 100.0).await;
    }
    for _ in 0..4 {
        heard.open();
        heard.close();
    }
    heard.nothing_comes("closed last").await;
    heard.ends().await;
}

/// Passes a call's words with the media server on, until the server's are held back.
async fn proxy(url: &str) -> (String, Arc<AtomicBool>) {
    let server = url
        .split_once("://")
        .unwrap()
        .1
        .trim_end_matches('/')
        .to_owned();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("ws://{}", listener.local_addr().unwrap());
    let held = Arc::new(AtomicBool::new(false));
    let holding = held.clone();
    tokio::spawn(async move {
        while let Ok((app, _)) = listener.accept().await {
            let server = tokio::net::TcpStream::connect(&server).await.unwrap();
            let (mut from_app, mut to_app) = app.into_split();
            let (mut from_server, mut to_server) = server.into_split();
            let held = holding.clone();
            tokio::spawn(async move { tokio::io::copy(&mut from_app, &mut to_server).await });
            tokio::spawn(async move {
                let mut some = vec![0; 16 * 1024];
                while let Ok(n @ 1..) = from_server.read(&mut some).await {
                    while held.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    if to_app.write_all(&some[..n]).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (address, held)
}

/// A screen with a sound. As it's captured the media server falls silent, so the sound
/// stays on its way.
#[derive(Debug, Clone)]
struct Stalling {
    silence: Arc<AtomicBool>,
    captured: Arc<AtomicBool>,
}

impl ScreenSource for Stalling {
    fn support(&self) -> ShareSupport {
        TestScreens::default().support()
    }

    fn open(
        &self,
        _: ShareTarget,
        _: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Ok(Box::new(self.clone()))
    }
}

impl OpenSource for Stalling {
    fn size(&self) -> FrameSize {
        FrameSize {
            width: 320,
            height: 180,
        }
    }

    fn shows_this_app(&self) -> bool {
        false
    }

    fn sound(&self) -> Option<ShareSound> {
        Some(ShareSound {
            of: SoundOf::App(None),
            source: Arc::new(Tone { hz: NEXT }),
        })
    }

    fn start(self: Box<Self>, _: FrameOut) -> Result<Capture, CaptureError> {
        struct Ends(Arc<AtomicBool>);
        impl Drop for Ends {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.silence.store(true, Ordering::SeqCst);
        self.captured.store(true, Ordering::SeqCst);
        Ok(Capture::new(Ends(self.captured.clone())))
    }
}

/// An app of ours whose share is up, with its sound still on its way.
async fn shares_with_its_sound_on_its_way(heard: &Heard) -> (LiveKitCall, Stalling) {
    let sources = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
    ];
    let mut pass = pass(&heard.media, heard.channel, &sources);
    let (url, silence) = proxy(&pass.url).await;
    pass.url = url;
    let screen = Stalling {
        silence,
        captured: Arc::default(),
    };
    let engine = LiveKitEngine::headless(Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    })
    .with_screens(Arc::new(screen.clone()));
    let (events, _) = CallEvents::channel();
    let devices = DeviceSelection::default();
    let (controls, people) = (controls(false, false), PersonVolumes::new());
    let (bo, _) = LiveKitCall::connect(engine, pass, controls, people, devices, events)
        .await
        .unwrap();
    bo.share(ShareSlot::First, ShareTarget::Screen(1), true)
        .await
        .unwrap();
    captured(&screen, true).await;
    bo.share_sound(true, 0);
    // Past the moment it's asked for.
    tokio::time::sleep(Duration::from_millis(300)).await;
    (bo, screen)
}

async fn captured(screen: &Stalling, is: bool) {
    let soon = Duration::from_secs(if is { 20 } else { 1 });
    let from = Instant::now();
    while screen.captured.load(Ordering::SeqCst) != is {
        assert!(from.elapsed() < soon, "captured should be {is}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_stopped_before_its_sound_is_in_ends_at_once_and_leaves_no_sound() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, screen) = shares_with_its_sound_on_its_way(&heard).await;
    let stopping = tokio::spawn(bo.stop_sharing(ShareSlot::First));
    captured(&screen, false).await;
    screen.silence.store(false, Ordering::SeqCst);
    tokio::time::timeout(T, stopping).await.unwrap().unwrap();
    let who = bo.room.local_participant().identity().to_string();
    let until = Instant::now() + Duration::from_secs(3);
    let mut there = true;
    while Instant::now() < until {
        there = !tracks_of(&heard.you.room, &who, TrackSource::ScreenshareAudio).is_empty();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!there, "others see no sound of it");
    assert!(!sent_from(&bo, TrackSource::ScreenshareAudio));
    assert!(!sent_from(&bo, TrackSource::Screenshare));
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hanging_up_before_a_shares_sound_is_in_ends_the_share_at_once() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, screen) = shares_with_its_sound_on_its_way(&heard).await;
    let over = tokio::spawn(Box::new(bo).hang_up());
    captured(&screen, false).await;
    screen.silence.store(false, Ordering::SeqCst);
    tokio::time::timeout(T, over).await.unwrap().unwrap();
    heard.ends().await;
}

/// A sound of which a test decides how starting it goes, and when it ends.
#[derive(Default)]
struct Moody {
    /// Starting it waits while this is set.
    slow: AtomicBool,
    refuses: AtomicBool,
    /// Where the last one sends its sound.
    out: Mutex<Option<SoundOut>>,
    /// Those capturing now.
    running: Arc<AtomicUsize>,
}

struct Runs(Arc<AtomicUsize>);

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl SoundSource for Moody {
    fn start(&self, out: SoundOut) -> Result<Capture, CaptureError> {
        while self.slow.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.refuses.load(Ordering::SeqCst) {
            return Err(CaptureError::Failed("not today".into()));
        }
        *self.out.lock().unwrap() = Some(out);
        self.running.fetch_add(1, Ordering::SeqCst);
        Ok(Capture::new(Runs(self.running.clone())))
    }
}

/// Your side alone: no call is needed to see what is captured, and what is said of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_sound_that_wont_start_or_stops_says_so_and_one_called_off_captures_nothing() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let room = heard.you.room.clone();
    let (events, mut said) = CallEvents::channel();
    let own = OwnSound::new(events);
    let moody = Arc::new(Moody::default());
    let capturing = |wanted| {
        let moody = moody.clone();
        async move {
            let until = Instant::now() + T;
            while moody.running.load(Ordering::SeqCst) != wanted {
                assert!(Instant::now() < until, "{wanted} should be capturing");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    own.turn_on(room.clone(), 0);
    drop(own.offer(Some(moody.clone())));
    tokio::time::sleep(Duration::from_millis(100)).await;
    capturing(0).await;

    moody.refuses.store(true, Ordering::SeqCst);
    own.turn_on(room.clone(), 0);
    said_of_sound(&mut said, ShareSoundState::Failed("not today".into())).await;
    moody.refuses.store(false, Ordering::SeqCst);

    // This call may send its microphone alone.
    own.turn_on(room.clone(), 0);
    said_of_sound(&mut said, ShareSoundState::NotAllowed).await;
    capturing(1).await;
    let out = moody.out.lock().unwrap().clone().unwrap();
    out.ended(CaptureEnd::Stopped);
    said_of_sound(&mut said, ShareSoundState::Off).await;
    capturing(0).await;

    moody.slow.store(true, Ordering::SeqCst);
    own.turn_on(room.clone(), 0);
    own.turn_off(room.clone());
    said_of_sound(&mut said, ShareSoundState::Off).await;
    moody.slow.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(200)).await;
    capturing(0).await;
    assert!(said.try_recv().is_err(), "nothing more to say");

    own.turn_on(room.clone(), 0);
    capturing(1).await;
    own.fall_silent();
    capturing(0).await;
    // The word of one that is over doesn't count.
    let late = moody.out.lock().unwrap().clone().unwrap();
    late.ended(CaptureEnd::Failed("late".into()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Ok(event) = said.try_recv() {
        assert_eq!(event, CallEvent::ShareSound(ShareSoundState::NotAllowed));
    }
    heard.ends().await;
}
