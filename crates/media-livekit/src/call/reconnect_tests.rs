//! What you stopped stays stopped through a full reconnect, when the SDK publishes
//! everything anew under new ids, and what it couldn't publish again isn't said to be on.
//! Against a real LiveKit; skipped unless one is running
//! (tests/calls.rs's header says how).

use std::time::Duration;

use livekit::SimulateScenario;
use yapp_client_core::call::NoiseSuppression;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MaySend, MediaBackend as _, Occupant, Pass};

use super::microphone_tests::a_reconnect_is_in_line;
use super::relay::Relay;
use super::*;
use crate::capture::{ScreenSource, TestScreens};
use crate::{Headless, Pace};

/// Longer than anything here takes on a busy machine.
pub(super) const T: Duration = Duration::from_secs(20);

/// A test's turn to have its calls on, while held: [`AT_ONCE`] tests have one. Each call
/// encodes and decodes, which is much for a small machine to do many times over. A test
/// takes one turn for all its calls: with two they could wait for each other.
pub(crate) async fn turn() -> Turn {
    static TURNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(AT_ONCE);
    TURNS.acquire().await.expect("never closed")
}

/// How many of these tests run beside each other. They mostly wait for real time to pass,
/// so one at a time took ten minutes with the machine idle.
const AT_ONCE: usize = 3;

pub(crate) type Turn = tokio::sync::SemaphorePermit<'static>;

/// One call through the LiveKit under test.
pub(super) struct Placed {
    pub(super) call: LiveKitCall,
    pub(super) media: LiveKit,
    pub(super) channel: String,
    pub(super) heard: mpsc::UnboundedReceiver<CallEvent>,
}

/// A headless call and the turn for it, if there is a LiveKit to place it through.
async fn placed() -> Option<(Turn, Placed)> {
    placed_at(None).await
}

/// The same, with LiveKit's signalling at `url` for it.
async fn placed_at(url: Option<&str>) -> Option<(Turn, Placed)> {
    let turn = turn().await;
    let silent = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    };
    Some((turn, placed_through(url, ChannelId::new(), silent).await?))
}

/// The LiveKit under test, if there is one.
pub(super) fn livekit() -> Option<LiveKit> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let Some(url) = var("YAPP_TEST_LIVEKIT_URL") else {
        eprintln!("skipped: set YAPP_TEST_LIVEKIT_URL (see tests/calls.rs's header)");
        return None;
    };
    let livekit = LiveKit::new(LiveKitConfig {
        api_url: url.replacen("ws", "http", 1),
        public_url: url,
        api_key: var("YAPP_TEST_LIVEKIT_KEY").expect("its key"),
        api_secret: ApiSecret::new(var("YAPP_TEST_LIVEKIT_SECRET").expect("its secret")),
    });
    Some(livekit.unwrap())
}

/// A pass into `channel` for someone new, to send `sources`.
pub(super) fn pass(media: &LiveKit, channel: ChannelId, sources: &[MediaSource]) -> MediaPass {
    let now = time::OffsetDateTime::now_utc();
    let pass = media.admit(&Pass {
        user: UserId::new(),
        channel,
        not_before: now - time::Duration::seconds(5),
        expires_at: now + time::Duration::minutes(5),
        sources: sources.to_vec(),
    });
    MediaPass {
        url: pass.url,
        token: pass.token,
        microphone: sources.contains(&MediaSource::Microphone),
        share_max_kbps: None,
    }
}

/// A call in `channel` that says and hears as `audio` does.
pub(super) async fn placed_in(channel: ChannelId, audio: Headless) -> Option<Placed> {
    placed_through(None, channel, audio).await
}

/// As [`placed_in`], with LiveKit's signalling at `url` for this call.
pub(super) async fn placed_through(
    url: Option<&str>,
    channel: ChannelId,
    audio: Headless,
) -> Option<Placed> {
    let media = livekit()?;
    let sources = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
        MediaSource::Camera,
        MediaSource::SecondScreen,
    ];
    let mut pass = pass(&media, channel, &sources);
    if let Some(url) = url {
        pass.url = url.to_owned();
    }
    Some(placed_with(media, channel, pass, audio).await)
}

/// A call in `channel` with `pass` to it.
pub(super) async fn placed_with(
    media: LiveKit,
    channel: ChannelId,
    pass: MediaPass,
    audio: Headless,
) -> Placed {
    placed_sharing(
        media,
        channel,
        pass,
        audio,
        Arc::new(TestScreens::default()),
    )
    .await
}

/// As [`placed_with`], with these to share.
pub(super) async fn placed_sharing(
    media: LiveKit,
    channel: ChannelId,
    pass: MediaPass,
    audio: Headless,
    screens: Arc<dyn ScreenSource>,
) -> Placed {
    let hear = audio.hear.clone();
    let mut engine = LiveKitEngine::headless(audio).with_screens(screens);
    if let Some(hear) = hear {
        engine = engine.with_share_ear(hear);
    }
    placed_by(engine, media, channel, pass).await
}

/// The call that `engine` places in `channel` with `pass`.
pub(super) async fn placed_by(
    engine: LiveKitEngine,
    media: LiveKit,
    channel: ChannelId,
    pass: MediaPass,
) -> Placed {
    let (events, heard) = CallEvents::channel();
    let (call, _) = LiveKitCall::connect(
        engine,
        pass,
        CallControls {
            send: true,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
            quieter_shares: false,
            voice_places: false,
        },
        PersonVolumes::new(),
        DeviceSelection::default(),
        events,
    )
    .await
    .unwrap();
    Placed {
        call,
        media,
        channel: channel.to_string(),
        heard,
    }
}

impl Placed {
    /// The ids the call's own track from `source` is published under.
    pub(super) fn sids(&self, source: TrackSource) -> Vec<TrackSid> {
        let all = self.call.room.local_participant().track_publications();
        let from = |p: &&LocalTrackPublication| p.source() == source;
        all.values().filter(from).map(|p| p.sid()).collect()
    }

    /// The server lets this call send `sources` from now on, and nothing else.
    pub(super) async fn may_send(&self, sources: &[MediaSource]) {
        let who = Occupant {
            room: self.channel.clone(),
            identity: self.call.room.local_participant().identity().to_string(),
        };
        let may = MaySend {
            sources: sources.to_vec(),
            data: false,
        };
        let there = self.media.restrict(&who, &may).await.unwrap();
        assert!(there.is_some(), "in the room");
    }

    /// Whether LiveKit carries a track of `source` (its name for it) from this call.
    pub(super) async fn carried(&self, source: &str) -> bool {
        let tracks = self.media.published(&self.channel).await.unwrap();
        tracks.iter().any(|(_, s)| s == source)
    }

    /// Wait until LiveKit has seen every microphone of this call go.
    pub(super) async fn no_microphone_is_carried(&self) {
        let me = self.call.room.local_participant().identity().to_string();
        let gone = async {
            loop {
                let tracks = self.media.published(&self.channel).await.unwrap();
                if !tracks.contains(&(me.clone(), "MICROPHONE".to_owned())) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let gone = tokio::time::timeout(T, gone).await;
        gone.expect("the server sees the microphone go");
    }

    pub(super) async fn comes_to_carry(&self, source: &str, wanted: bool) -> bool {
        let until = Instant::now() + T;
        while Instant::now() < until {
            if self.carried(source).await == wanted {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        eprintln!(
            "{source} carried isn't {wanted} after {T:?}: {}",
            self.sending().await
        );
        false
    }

    /// What the call's own video is doing, to tell one that isn't published, encoded or
    /// sent from one that LiveKit didn't take.
    async fn sending(&self) -> String {
        let room = &self.call.room;
        let published = room.local_participant().track_publications();
        let mut said = format!(
            "{:?}, publishes {}",
            room.connection_state(),
            published.len()
        );
        let stats = room.get_stats().await.map(|s| s.publisher_stats);
        for stat in stats.unwrap_or_default() {
            if let RtcStats::OutboundRtp(out) = stat
                && out.stream.kind == "video"
            {
                said += &format!(
                    "; {} by {:?}: {} frames encoded, {} bytes sent, aiming at {} bit/s, held back by {:?}",
                    out.outbound.rid,
                    out.outbound.encoder_implementation,
                    out.outbound.frames_encoded,
                    out.sent.bytes_sent,
                    out.outbound.target_bitrate,
                    out.outbound.quality_limitation_reason,
                );
            }
        }
        said
    }

    pub(super) async fn reconnect_in_full(&self) {
        let full = SimulateScenario::FullReconnect;
        self.call.room.simulate_scenario(full).await.unwrap();
    }

    /// Wait until `until` holds, looking often enough to act within a republish.
    pub(super) async fn wait(&self, until: impl Fn(&Self) -> bool) {
        let looking = async {
            while !until(self) {
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(T, looking).await.expect("in time");
    }

    /// Reconnect in full until `video` is out of the room, on its way back in. The SDK may
    /// have it back before anyone looked: then once more, for a while.
    async fn reconnect_until_out(&self, video: Video) {
        let give_up = Instant::now() + 2 * T;
        for round in 1.. {
            assert!(
                Instant::now() < give_up,
                "{video:?} was back before anyone looked, {} times",
                round - 1
            );
            self.wait(|p| p.call.room.connection_state() == ConnectionState::Connected)
                .await;
            let before = self.sids(video.source());
            self.reconnect_in_full().await;
            self.wait(|p| p.sids(video.source()) != before).await;
            if self.sids(video.source()).is_empty() {
                return;
            }
        }
    }

    /// Whether `video` stays gone, past the end of a reconnect still going on: from the
    /// call's own list too, as LiveKit names a track only once a picture of it came.
    async fn stays_gone(&self, video: Video) -> bool {
        self.wait(|p| p.call.room.connection_state() == ConnectionState::Connected)
            .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        self.sids(video.source()).is_empty() && !self.carried(video.name()).await
    }

    /// The first of what the call said that `is` what's waited for.
    pub(super) async fn hears<R>(&mut self, is: impl Fn(CallEvent) -> Option<R>) -> R {
        let heard = async {
            loop {
                if let Some(it) = is(self.heard.recv().await.expect("a call")) {
                    return it;
                }
            }
        };
        tokio::time::timeout(T, heard).await.expect("said")
    }
}

impl Placed {
    /// As if the SDK couldn't publish `video` anew: out of the room behind
    /// the call's back, and a full reconnect that ends without it.
    async fn reconnect_without(&self, video: Video) {
        for sid in self.sids(video.source()) {
            let me = self.call.room.local_participant();
            me.unpublish_track(&sid).await.unwrap();
        }
        self.reconnect_in_full().await;
    }
}

/// What a call sends and stops: your share, a second one, or your camera.
#[derive(Debug, Clone, Copy)]
pub(super) enum Video {
    Share,
    Second,
    Camera,
}

impl Video {
    fn source(self) -> TrackSource {
        match self {
            Video::Share => TrackSource::Screenshare,
            Video::Second => TrackSource::Unknown,
            Video::Camera => TrackSource::Camera,
        }
    }

    /// LiveKit's name for it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Video::Share => "SCREEN_SHARE",
            Video::Second => "UNKNOWN",
            Video::Camera => "CAMERA",
        }
    }

    pub(super) async fn start(self, call: &LiveKitCall) {
        match self {
            Video::Share => call
                .share(ShareSlot::First, ShareTarget::Screen(1), true)
                .await
                .map(drop),
            Video::Second => call
                .share(ShareSlot::Second, ShareTarget::Screen(1), true)
                .await
                .map(drop),
            Video::Camera => call.start_camera(CameraSetup::default()).await,
        }
        .unwrap();
    }

    async fn stop(self, call: &LiveKitCall) {
        match self {
            Video::Share => call.stop_sharing(ShareSlot::First).await,
            Video::Second => call.stop_sharing(ShareSlot::Second).await,
            Video::Camera => call.stop_camera().await,
        }
    }
}

async fn stopped_after_a_full_reconnect_its_out_of_the_room(video: Video) {
    let Some((_turn, placed)) = placed().await else {
        return;
    };
    video.start(&placed.call).await;
    assert!(placed.comes_to_carry(video.name(), true).await);
    let before = placed.sids(video.source());

    placed.reconnect_in_full().await;
    let anew = |p: &Placed| {
        let now = p.sids(video.source());
        !now.is_empty() && now != before
    };
    placed.wait(anew).await;
    assert!(placed.comes_to_carry(video.name(), true).await);
    video.stop(&placed.call).await;
    assert!(
        placed.comes_to_carry(video.name(), false).await,
        "still sent"
    );
    assert!(placed.stays_gone(video).await, "still published");
    Box::new(placed.call).hang_up().await;
}

async fn stopped_during_a_full_reconnect_it_doesnt_come_back(video: Video) {
    let Some((_turn, placed)) = placed().await else {
        return;
    };
    video.start(&placed.call).await;
    assert!(placed.comes_to_carry(video.name(), true).await);

    placed.reconnect_until_out(video).await;
    video.stop(&placed.call).await;
    assert!(placed.stays_gone(video).await, "came back");
    Box::new(placed.call).hang_up().await;
}

/// Why `video` ended by itself, if `heard` says so.
fn ended(video: Video, heard: &CallEvent) -> Option<CaptureEnd> {
    match (video, heard) {
        (Video::Share, CallEvent::ShareEnded(ShareSlot::First, end))
        | (Video::Second, CallEvent::ShareEnded(ShareSlot::Second, end))
        | (Video::Camera, CallEvent::CameraEnded(end)) => Some(end.clone()),
        _ => None,
    }
}

async fn lost_in_a_reconnect_its_said_to_have_ended(video: Video) {
    let Some((_turn, mut placed)) = placed().await else {
        return;
    };
    video.start(&placed.call).await;
    placed.reconnect_without(video).await;
    let why = placed.hears(|heard| ended(video, &heard)).await;
    assert!(matches!(why, CaptureEnd::Failed(_)), "{why:?}");
    Box::new(placed.call).hang_up().await;
}

async fn sent_again_after_a_reconnect_it_goes_on(video: Video) {
    let Some((_turn, mut placed)) = placed().await else {
        return;
    };
    video.start(&placed.call).await;
    placed.reconnect_in_full().await;
    let over = |heard| matches!(heard, CallEvent::Reconnected).then_some(());
    placed.hears(over).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(heard) = placed.heard.try_recv() {
        assert_eq!(ended(video, &heard), None);
    }
    assert!(placed.comes_to_carry(video.name(), true).await);
    Box::new(placed.call).hang_up().await;
}

/// A second full reconnect comes before the SDK has `video` back after the first. It's
/// announced once more then, and until the server has answered the call isn't back.
async fn on_its_way_back_through_a_second_reconnect_it_goes_on(video: Video) {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let (_turn, mut placed) = placed_at(Some(&relay.url)).await.unwrap();
    video.start(&placed.call).await;
    assert!(placed.comes_to_carry(video.name(), true).await);
    let me = placed.call.room.local_participant();
    let microphone = LocalTrack::Audio(placed.call.microphone.track());

    relay.hold_announced(0);
    placed.reconnect_in_full().await;
    // Your microphone and the video.
    placed.wait(|_| relay.announced_so_far() == 2).await;
    let session = me.sid();
    placed.reconnect_in_full().await;
    a_reconnect_is_in_line(&me, &microphone).await;
    relay.let_announced(2);
    placed.wait(|_| relay.announced_so_far() == 4).await;
    assert_ne!(me.sid(), session, "announced in a new session");
    // Long enough for the call to say that it's back.
    tokio::time::sleep(Duration::from_secs(1)).await;
    relay.let_announced(usize::MAX);
    let over = |heard| {
        assert_eq!(ended(video, &heard), None);
        matches!(heard, CallEvent::Reconnected).then_some(())
    };
    placed.hears(over).await;
    assert!(placed.comes_to_carry(video.name(), true).await);
    while let Ok(heard) = placed.heard.try_recv() {
        assert_eq!(ended(video, &heard), None);
    }
    Box::new(placed.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_on_its_way_back_through_a_second_reconnect_goes_on() {
    on_its_way_back_through_a_second_reconnect_it_goes_on(Video::Share).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_on_its_way_back_through_a_second_reconnect_goes_on() {
    on_its_way_back_through_a_second_reconnect_it_goes_on(Video::Camera).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_stopped_after_a_full_reconnect_is_out_of_the_room() {
    stopped_after_a_full_reconnect_its_out_of_the_room(Video::Share).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_stopped_after_a_full_reconnect_is_out_of_the_room() {
    stopped_after_a_full_reconnect_its_out_of_the_room(Video::Camera).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_stopped_during_a_full_reconnect_doesnt_come_back() {
    stopped_during_a_full_reconnect_it_doesnt_come_back(Video::Share).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_stopped_during_a_full_reconnect_doesnt_come_back() {
    stopped_during_a_full_reconnect_it_doesnt_come_back(Video::Camera).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_a_reconnect_lost_is_said_to_have_ended() {
    lost_in_a_reconnect_its_said_to_have_ended(Video::Share).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_sent_again_after_a_reconnect_goes_on() {
    sent_again_after_a_reconnect_it_goes_on(Video::Share).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_a_reconnect_lost_is_said_to_have_ended() {
    lost_in_a_reconnect_its_said_to_have_ended(Video::Camera).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_sent_again_after_a_reconnect_goes_on() {
    sent_again_after_a_reconnect_it_goes_on(Video::Camera).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_share_stopped_during_a_full_reconnect_doesnt_come_back() {
    stopped_during_a_full_reconnect_it_doesnt_come_back(Video::Second).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_share_a_reconnect_lost_is_said_to_have_ended() {
    lost_in_a_reconnect_its_said_to_have_ended(Video::Second).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_share_sent_again_after_a_reconnect_goes_on() {
    sent_again_after_a_reconnect_it_goes_on(Video::Second).await;
}
