//! What you receive of others through a full reconnect of yours: all you heard and watched
//! comes back, and what you turned off meanwhile doesn't. Against a real LiveKit; skipped
//! unless one is running (tests/calls.rs's header says how).

use std::time::Duration;

use livekit::webrtc::stats::RtcStats;
use yapp_client_core::call::NoiseSuppression;
use yapp_domain::ChannelId;

use super::reconnect_tests::{Placed, T, Turn, placed_in, turn};
use super::*;
use crate::{Headless, Pace};

/// As quiet as nobody speaking: a tone's loudest sample is 8000.
const SILENT: u16 = 200;

/// The media server ends audio it pauses with a second of silent packets.
const LAST_PACKETS: Duration = Duration::from_secs(2);

/// When something was last heard or seen.
#[derive(Clone, Default)]
struct Last(Arc<Mutex<Option<Instant>>>);

impl Last {
    fn now(&self) {
        *self.0.lock().unwrap() = Some(Instant::now());
    }

    /// The frames of a picture, each noted.
    fn frames(&self) -> ShareFrames {
        let last = self.clone();
        ShareFrames::new(move |_| last.now())
    }

    /// Whether it comes soon, by something from well after `from`: what was on its way by
    /// then doesn't count.
    async fn comes_after(&self, from: Instant) -> bool {
        let from = from + Duration::from_millis(700);
        while from.elapsed() < T {
            if self.0.lock().unwrap().is_some_and(|at| at > from) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }
}

/// You, and someone who speaks, shares their screen and has their camera on.
struct Together {
    _turn: Turn,
    you: Placed,
    ada: Placed,
    voice: Last,
    share: Last,
    camera: Last,
}

const TILE: TileSize = TileSize {
    width: 320,
    height: 180,
};

async fn together() -> Option<Together> {
    let turn = turn().await;
    let channel = ChannelId::new();
    let voice = Last::default();
    let hear = {
        let voice = voice.clone();
        move |_: &str, samples: &[i16]| {
            if samples.iter().any(|s| s.unsigned_abs() > SILENT) {
                voice.now();
            }
        }
    };
    let quiet = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: Some(Arc::new(hear)),
        pace: Pace::default(),
    };
    let speaking = Headless {
        say: Headless::tone(440.0),
        hear: None,
        pace: Pace::default(),
    };
    let you = placed_in(channel, quiet).await?;
    let ada = placed_in(channel, speaking).await?;
    ada.call
        .share(ShareSlot::First, ShareTarget::Screen(1), true)
        .await
        .unwrap();
    ada.call.start_camera(CameraSetup::default()).await.unwrap();
    Some(Together {
        _turn: turn,
        you,
        ada,
        voice,
        share: Last::default(),
        camera: Last::default(),
    })
}

impl Together {
    fn ada(&self) -> String {
        let me = self.ada.call.room.local_participant();
        me.identity().to_string()
    }

    fn watch_both(&self) {
        let call = &self.you.call;
        call.watch(&self.ada(), ShareSlot::First, self.share.frames());
        call.watch_camera(&self.ada(), TILE, self.camera.frames());
    }

    /// Whether ada's voice, share and camera come to you, from now on.
    async fn come(&self) -> [bool; 3] {
        let now = Instant::now();
        let (voice, share, camera) = futures_util::join!(
            self.voice.comes_after(now),
            self.share.comes_after(now),
            self.camera.comes_after(now),
        );
        [voice, share, camera]
    }

    fn theirs(&self, source: TrackSource) -> Option<RemoteTrackPublication> {
        let people = self.you.call.room.remote_participants();
        let all = people.values().flat_map(|p| p.track_publications());
        all.map(|(_, track)| track).find(|t| t.source() == source)
    }

    async fn reconnected(&mut self) {
        let over = |heard| matches!(heard, CallEvent::Reconnected).then_some(());
        self.you.hears(over).await;
    }

    /// The packets that came of everything, so far.
    async fn packets(&self) -> u64 {
        let stats = self.you.call.room.get_stats().await.unwrap();
        // One connection carries both ways, so what comes may be in either list.
        let all = stats.publisher_stats.iter().chain(&stats.subscriber_stats);
        let came = all.filter_map(|s| match s {
            RtcStats::InboundRtp(rtp) => Some(rtp.received.packets_received),
            _ => None,
        });
        came.sum()
    }

    async fn over(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.ada.call).hang_up().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_full_reconnect_you_hear_and_see_others_again() {
    let Some(mut call) = together().await else {
        return;
    };
    call.watch_both();
    assert_eq!(
        call.come().await,
        [true; 3],
        "voice, share, camera at first"
    );
    call.you.reconnect_in_full().await;
    call.reconnected().await;
    assert_eq!(call.come().await, [true; 3], "voice, share, camera after");
    call.over().await;
}

/// Deafened, and the pictures closed, just as what you received was asked for anew.
#[tokio::test(flavor = "multi_thread")]
async fn what_you_turn_off_during_a_full_reconnect_stays_off() {
    let Some(mut call) = together().await else {
        return;
    };
    call.watch_both();
    assert_eq!(
        call.come().await,
        [true; 3],
        "voice, share, camera at first"
    );
    let before = call.theirs(TrackSource::Camera).unwrap();
    call.you.reconnect_in_full().await;
    let gone = || !before.is_subscribed();
    call.you.wait(|_| gone()).await;
    let asked = |call: &Together| {
        let camera = call.theirs(TrackSource::Camera);
        camera.is_some_and(|c| c.is_desired() && !c.is_subscribed())
    };
    call.you.wait(|_| asked(&call)).await;
    let ada = call.ada();
    call.you.call.unwatch(&ada, ShareSlot::First);
    call.you.call.unwatch_camera(&ada);
    call.you.call.apply(CallControls {
        send: true,
        deafened: true,
        noise_suppression: NoiseSuppression::Off,
        even_voices: false,
        quieter_shares: false,
        voice_places: false,
    });
    call.reconnected().await;

    tokio::time::sleep(LAST_PACKETS).await;
    let before = call.packets().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(call.packets().await, before, "still sent to you");
    call.over().await;
}

/// Pictures you never opened, too: nobody asked for them.
#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_opens_no_picture_you_hadnt() {
    let Some(mut call) = together().await else {
        return;
    };
    call.you.reconnect_in_full().await;
    call.reconnected().await;
    assert!(call.voice.comes_after(Instant::now()).await);
    for source in [TrackSource::Screenshare, TrackSource::Camera] {
        let picture = call.theirs(source).expect("published");
        assert!(!picture.is_desired(), "{source:?}");
    }
    call.over().await;
}
