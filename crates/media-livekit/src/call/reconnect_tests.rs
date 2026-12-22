//! What you stopped stays stopped through a full reconnect, when the SDK publishes
//! everything anew under new ids. Against a real LiveKit; skipped unless one is running
//! (tests/calls.rs's header says how).

use std::time::Duration;

use livekit::SimulateScenario;
use yapp_client_core::call::NoiseSuppression;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend as _, Pass};

use super::*;
use crate::{Headless, Pace};

/// Longer than anything here takes on a busy machine.
pub(super) const T: Duration = Duration::from_secs(20);

/// A test's turn to have its calls on, while held. Each call encodes and decodes, which is
/// much for a small machine to do several times over. A test takes one turn for all its
/// calls: two would wait for each other.
pub(super) async fn turn() -> Turn {
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    TURN.lock().await
}

pub(super) type Turn = tokio::sync::MutexGuard<'static, ()>;

/// One call through the LiveKit under test.
pub(super) struct Placed {
    pub(super) call: LiveKitCall,
    pub(super) media: LiveKit,
    pub(super) channel: String,
    pub(super) heard: mpsc::UnboundedReceiver<CallEvent>,
}

/// A headless call and the turn for it, if there is a LiveKit to place it through.
async fn placed() -> Option<(Turn, Placed)> {
    let turn = turn().await;
    let silent = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    };
    Some((turn, placed_in(ChannelId::new(), silent).await?))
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
    }
}

/// A call in `channel` that says and hears as `audio` does.
pub(super) async fn placed_in(channel: ChannelId, audio: Headless) -> Option<Placed> {
    let media = livekit()?;
    let sources = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::Camera,
    ];
    let pass = pass(&media, channel, &sources);
    let (events, heard) = CallEvents::channel();
    let (call, _) = LiveKitCall::connect(
        LiveKitEngine::headless(audio),
        pass,
        CallControls {
            send: true,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
        },
        DeviceSelection::default(),
        events,
    )
    .await
    .unwrap();
    Some(Placed {
        call,
        media,
        channel: channel.to_string(),
        heard,
    })
}

impl Placed {
    /// The ids the call's own track from `source` is published under.
    pub(super) fn sids(&self, source: TrackSource) -> Vec<TrackSid> {
        let all = self.call.room.local_participant().track_publications();
        let from = |p: &&LocalTrackPublication| p.source() == source;
        all.values().filter(from).map(|p| p.sid()).collect()
    }

    /// Whether LiveKit carries a track of `source` (its name for it) from this call.
    async fn carried(&self, source: &str) -> bool {
        let tracks = self.media.published(&self.channel).await.unwrap();
        tracks.iter().any(|(_, s)| s == source)
    }

    async fn comes_to_carry(&self, source: &str, wanted: bool) -> bool {
        let until = Instant::now() + T;
        while Instant::now() < until {
            if self.carried(source).await == wanted {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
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

    /// Whether `source` stays gone: past the end of a reconnect still going on.
    async fn stays_gone(&self, source: &str) -> bool {
        self.wait(|p| p.call.room.connection_state() == ConnectionState::Connected)
            .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        !self.carried(source).await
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

const SCREEN: &str = "SCREEN_SHARE";

#[tokio::test(flavor = "multi_thread")]
async fn a_share_stopped_after_a_full_reconnect_is_out_of_the_room() {
    let Some((_turn, placed)) = placed().await else {
        return;
    };
    placed.call.share(ShareTarget::Screen(1)).await.unwrap();
    assert!(placed.comes_to_carry(SCREEN, true).await);
    let before = placed.sids(TrackSource::Screenshare);

    placed.reconnect_in_full().await;
    let anew = |p: &Placed| {
        let now = p.sids(TrackSource::Screenshare);
        !now.is_empty() && now != before
    };
    placed.wait(anew).await;
    placed.call.stop_sharing().await;
    assert!(placed.comes_to_carry(SCREEN, false).await, "still sent");
    assert!(placed.stays_gone(SCREEN).await);
    Box::new(placed.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_stopped_during_a_full_reconnect_doesnt_come_back() {
    let Some((_turn, placed)) = placed().await else {
        return;
    };
    placed.call.share(ShareTarget::Screen(1)).await.unwrap();
    assert!(placed.comes_to_carry(SCREEN, true).await);

    placed.reconnect_in_full().await;
    // Out of the room, and on its way back in.
    placed
        .wait(|p| p.sids(TrackSource::Screenshare).is_empty())
        .await;
    placed.call.stop_sharing().await;
    assert!(placed.stays_gone(SCREEN).await, "came back");
    Box::new(placed.call).hang_up().await;
}
