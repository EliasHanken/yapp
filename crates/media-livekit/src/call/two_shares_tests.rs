//! Two shares of one person at once (`share.second.v1`): each is sent, received and stopped
//! without the other, and an app from before it finds one. Against a real LiveKit; skipped
//! unless one is running (tests/calls.rs's header says how).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use livekit::webrtc::prelude::I420Buffer;
use livekit::webrtc::stats::RtcStats;
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::reconnect_tests::{Placed, T, Turn, pass, placed_in, placed_sharing, placed_with, turn};
use super::*;
use crate::capture::test_screens::NotesHiding;
use crate::capture::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, TestScreens,
};
use crate::{Headless, Pace};

/// How long each amount of what is sent is measured over.
const WHILE: Duration = Duration::from_secs(3);

fn silent() -> Headless {
    Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    }
}

/// Ada, who shares two screens, and you in the same call.
struct Two {
    _turn: Turn,
    ada: Placed,
    you: Placed,
}

/// Pictures that came, counted.
#[derive(Clone, Default)]
struct Came(Arc<Mutex<u32>>);

impl Came {
    fn frames(&self) -> ShareFrames {
        let came = self.clone();
        ShareFrames::new(move |_| *came.0.lock().unwrap() += 1)
    }

    fn so_far(&self) -> u32 {
        *self.0.lock().unwrap()
    }
}

async fn eventually(done: impl AsyncFn() -> bool) -> bool {
    let from = Instant::now();
    while from.elapsed() < T {
        if done().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

async fn two() -> Option<Two> {
    let turn = turn().await;
    let channel = ChannelId::new();
    let ada = placed_in(channel, silent()).await?;
    let you = placed_in(channel, silent()).await?;
    for (slot, screen) in [(ShareSlot::First, 1), (ShareSlot::Second, 2)] {
        let started = ada
            .call
            .share(slot, ShareTarget::Screen(screen), true)
            .await;
        let sound = started.unwrap().sound;
        assert_eq!(
            sound.is_some(),
            slot == ShareSlot::First,
            "one has the sound"
        );
    }
    let two = Two {
        _turn: turn,
        ada,
        you,
    };
    let both = async || two.theirs().len() == 2;
    assert!(eventually(both).await, "{:?}", two.theirs());
    Some(two)
}

impl Two {
    fn ada(&self) -> String {
        let me = self.ada.call.room.local_participant();
        me.identity().to_string()
    }

    /// Ada's pictures as LiveKit tells you of them.
    fn theirs(&self) -> Vec<RemoteTrackPublication> {
        let people = self.you.call.room.remote_participants();
        let all = people.values().flat_map(|p| p.track_publications());
        all.map(|(_, track)| track)
            .filter(|t| t.kind() == TrackKind::Video)
            .collect()
    }

    fn theirs_in(&self, slot: ShareSlot) -> RemoteTrackPublication {
        let mut theirs = self.theirs().into_iter();
        theirs.find(|t| t.source() == source_of(slot)).unwrap()
    }

    /// What ada has sent of each share so far, in bytes.
    async fn sent(&self) -> [u64; 2] {
        let room = &self.ada.call.room;
        let stats = room.get_stats().await.unwrap().publisher_stats;
        ShareSlot::BOTH.map(|slot| {
            let track = room.local_participant().track_publications();
            let track = track.into_values().find(|p| p.source() == source_of(slot));
            let track = track.and_then(|p| p.track()).unwrap();
            let LocalTrack::Video(track) = track else {
                panic!("a picture")
            };
            let id = track.rtc_track().id();
            let source = stats.iter().find_map(|s| match s {
                RtcStats::MediaSource(m) if m.source.track_identifier == id => Some(&m.rtc.id),
                _ => None,
            });
            let sent = stats.iter().filter_map(|s| match s {
                RtcStats::OutboundRtp(out) if Some(&out.outbound.media_source_id) == source => {
                    Some(out.sent.bytes_sent)
                }
                _ => None,
            });
            sent.sum()
        })
    }

    /// Kilobits a second ada sends of each from now on.
    async fn sends(&self) -> [u64; 2] {
        let before = self.sent().await;
        tokio::time::sleep(WHILE).await;
        let after = self.sent().await;
        [0, 1].map(|n| (after[n] - before[n]) * 8 / 1000 / WHILE.as_secs())
    }

    async fn over(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.ada.call).hang_up().await;
    }
}

/// What you don't open isn't fetched, and what nobody opened isn't sent either.
#[tokio::test(flavor = "multi_thread")]
async fn each_of_two_shares_is_sent_and_received_only_while_opened() {
    let Some(call) = two().await else { return };
    let (first, second) = (Came::default(), Came::default());
    let (ada, you) = (call.ada(), &call.you.call);
    let quiet = async |slot: ShareSlot| {
        let quiet = async || call.sends().await[slot.index()] == 0;
        eventually(quiet).await
    };
    assert!(quiet(ShareSlot::First).await && quiet(ShareSlot::Second).await);

    you.watch(&ada, ShareSlot::Second, second.frames());
    assert!(eventually(async || second.so_far() > 5).await);
    let sends = call.sends().await;
    eprintln!("the second opened, ada sends {sends:?} kbit/s");
    assert!(sends[0] == 0 && sends[1] > 0, "{sends:?}");
    assert!(
        !call.theirs_in(ShareSlot::First).is_desired(),
        "not asked for"
    );
    assert_eq!(first.so_far(), 0);

    you.watch(&ada, ShareSlot::First, first.frames());
    assert!(eventually(async || first.so_far() > 5).await);
    let sends = call.sends().await;
    eprintln!("both opened, ada sends {sends:?} kbit/s");
    assert!(sends[0] > 0 && sends[1] > 0, "{sends:?}");

    you.unwatch(&ada, ShareSlot::Second);
    assert!(quiet(ShareSlot::Second).await, "closed, it isn't sent");
    let (before, closed) = (first.so_far(), second.so_far());
    assert!(eventually(async || first.so_far() > before + 5).await);
    assert_eq!(second.so_far(), closed, "nor received");

    // Ada stops the first, and the second is there to open as before.
    call.ada.call.stop_sharing(ShareSlot::First).await;
    assert!(eventually(async || call.theirs().len() == 1).await);
    you.watch(&ada, ShareSlot::Second, second.frames());
    assert!(eventually(async || second.so_far() > closed + 5).await);
    call.over().await;
}

/// An app from before the second share receives every `screen_share` of whom it watches, and
/// nothing without a source.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_from_before_finds_the_first_alone() {
    let Some(call) = two().await else { return };
    let sources: Vec<_> = call.theirs().iter().map(|t| t.source()).collect();
    let screens = sources.iter().filter(|s| **s == TrackSource::Screenshare);
    assert_eq!(screens.count(), 1, "{sources:?}");
    assert!(sources.contains(&TrackSource::Unknown), "{sources:?}");
    assert!(call.ada.carried("SCREEN_SHARE").await && call.ada.carried("UNKNOWN").await);
    call.over().await;
}

/// A mute by whoever runs the room leaves both pictures, and losing the right to share takes
/// both.
#[tokio::test(flavor = "multi_thread")]
async fn the_right_to_share_covers_both() {
    let Some(call) = two().await else { return };
    let share = [MediaSource::ScreenShare, MediaSource::SecondScreen];
    call.ada.may_send(&share).await;
    call.ada.no_microphone_is_carried().await;
    assert!(call.ada.carried("SCREEN_SHARE").await && call.ada.carried("UNKNOWN").await);

    call.ada.may_send(&[MediaSource::Microphone]).await;
    assert!(call.ada.comes_to_carry("SCREEN_SHARE", false).await);
    assert!(call.ada.comes_to_carry("UNKNOWN", false).await);
    call.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_share_is_told_for_itself_whether_to_hide_this_app() {
    let Some(media) = super::reconnect_tests::livekit() else {
        return;
    };
    let _turn = turn().await;
    let channel = ChannelId::new();
    let sources = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::SecondScreen,
    ];
    let pass = pass(&media, channel, &sources);
    let screens = Arc::new(NotesHiding::default());
    let ada = placed_sharing(media, channel, pass, silent(), screens.clone()).await;
    let (first, second) = (ShareTarget::Screen(1), ShareTarget::Screen(2));
    for (slot, target, hide_app) in [
        (ShareSlot::First, first, true),
        (ShareSlot::Second, second, false),
        (ShareSlot::First, first, false),
        (ShareSlot::Second, second, true),
    ] {
        let started = ada.call.share(slot, target, hide_app).await.unwrap();
        assert_eq!(screens.told().last(), Some(&(target, hide_app)), "{slot:?}");
        assert_eq!(started.leaves_app_out, hide_app, "{slot:?}");
        assert_eq!(started.shows_this_app, !hide_app, "{slot:?}");
    }
    Box::new(ada.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_is_told_anew_whether_to_hide_this_app() {
    let Some(media) = super::reconnect_tests::livekit() else {
        return;
    };
    let _turn = turn().await;
    let channel = ChannelId::new();
    let sources = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::SecondScreen,
    ];
    let pass = pass(&media, channel, &sources);
    let screens = Arc::new(NotesHiding::default());
    let mut ada = placed_sharing(media, channel, pass, silent(), screens.clone()).await;
    let (one, two) = (ShareTarget::Screen(1), ShareTarget::Screen(2));
    for slot in ShareSlot::BOTH {
        ada.call.share(slot, one, true).await.unwrap();
        for (target, hide_app) in [(two, false), (one, true)] {
            ada.call.switch_share(slot, target, hide_app).await.unwrap();
            assert_eq!(screens.told().last(), Some(&(target, hide_app)), "{slot:?}");
            let started = loop {
                match ada.heard.recv().await.expect("the call goes on") {
                    CallEvent::ShareSwitched(of, to, started) if (of, to) == (slot, target) => {
                        break started;
                    }
                    _ => {}
                }
            };
            assert_eq!(started.leaves_app_out, hide_app, "{slot:?}");
            assert_eq!(started.shows_this_app, !hide_app, "{slot:?}");
        }
    }
    Box::new(ada.call).hang_up().await;
}

/// LiveKit holds what has no source to the pass too.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_right_no_second_share_gets_in() {
    let Some(media) = super::reconnect_tests::livekit() else {
        return;
    };
    let _turn = turn().await;
    let channel = ChannelId::new();
    let sources = [MediaSource::Microphone, MediaSource::ScreenShare];
    let pass = pass(&media, channel, &sources);
    let ada = placed_with(media, channel, pass, silent()).await;
    let screen = ShareTarget::Screen(1);
    let refused = ada.call.share(ShareSlot::Second, screen, true).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(!ada.carried("UNKNOWN").await);
    ada.call
        .share(ShareSlot::First, screen, true)
        .await
        .unwrap();
    assert!(ada.comes_to_carry("SCREEN_SHARE", true).await);
    Box::new(ada.call).hang_up().await;
}

/// Gives pictures at once, but the system says that it started only once it `answers`.
#[derive(Debug, Clone, Default)]
struct SlowToAnswer {
    answers: Arc<AtomicBool>,
}

impl ScreenSource for SlowToAnswer {
    fn support(&self) -> yapp_client_core::call::ShareSupport {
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

impl OpenSource for SlowToAnswer {
    fn size(&self) -> FrameSize {
        FrameSize {
            width: 640,
            height: 360,
        }
    }

    fn shows_this_app(&self) -> bool {
        false
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        // Not for ever: a test that fails would wait for it.
        let until = Instant::now() + T;
        while !self.answers.load(Ordering::SeqCst) && Instant::now() < until {
            out.frame(I420Buffer::new(640, 360));
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(Capture::new(()))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_seen_after_stop_while_the_capture_is_still_starting() {
    let Some(media) = super::reconnect_tests::livekit() else {
        return;
    };
    let _turn = turn().await;
    let channel = ChannelId::new();
    let sources = [MediaSource::ScreenShare, MediaSource::SecondScreen];
    let pass = pass(&media, channel, &sources);
    let you = placed_in(channel, silent())
        .await
        .expect("LiveKit is there");
    let screens = SlowToAnswer::default();
    let ada = placed_sharing(media, channel, pass, silent(), Arc::new(screens.clone())).await;
    let name = ada.call.room.local_participant().identity().to_string();
    for slot in ShareSlot::BOTH {
        screens.answers.store(false, Ordering::SeqCst);
        let starting = tokio::spawn(ada.call.share(slot, ShareTarget::Screen(1), true));
        let came = Came::default();
        you.call.watch(&name, slot, came.frames());
        assert!(eventually(async || came.so_far() > 5).await, "{slot:?}");

        let stopped = ada.call.stop_sharing(slot);
        // What was on its way by then still comes, on a busy machine for a while. The capture
        // goes on giving pictures all this time.
        let mut quiet = false;
        for _ in 0..8 {
            let before = came.so_far();
            tokio::time::sleep(Duration::from_secs(1)).await;
            quiet = came.so_far() == before;
            if quiet {
                break;
            }
        }
        assert!(quiet, "{slot:?}: seen after Stop");

        screens.answers.store(true, Ordering::SeqCst);
        stopped.await;
        let ended = starting.await.unwrap();
        assert!(matches!(ended, Err(CallError::ShareCancelled)), "{ended:?}");
        you.call.unwatch(&name, slot);
    }
    Box::new(you.call).hang_up().await;
    Box::new(ada.call).hang_up().await;
}
