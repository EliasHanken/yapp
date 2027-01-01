//! Stop, pressed while a share is still starting: it's gone from the call at once, whatever
//! it had got to, and the next one works. Against a real LiveKit; skipped unless one is
//! running (tests/calls.rs's header says how).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use livekit::webrtc::prelude::I420Buffer;
use yapp_client_core::call::{PreviewSize, SoundOf};
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::reconnect_tests::{Placed, T, Turn, livekit, pass, placed_in, placed_sharing, turn};
use super::relay::Relay;
use super::two_shares_tests::{eventually, silent};
use super::*;
use crate::capture::sound::{ShareSound, SoundSource};
use crate::capture::test_screens::Tone;
use crate::capture::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, TestScreens, stamp,
};

const SCREEN: ShareTarget = ShareTarget::Screen(1);
/// One that [`TestScreens`] has the sound of.
const PROGRAM: u64 = 1;

/// Gives pictures at once, but the system says that it started only once it `answers`. Each
/// has its number painted in, which comes through the encoder.
#[derive(Debug, Clone, Default)]
struct SlowToAnswer {
    answers: Arc<AtomicBool>,
    captured: Arc<AtomicU64>,
}

impl SlowToAnswer {
    fn answer(&self, answers: bool) {
        self.answers.store(answers, Ordering::SeqCst);
    }

    /// The number of the last picture captured so far.
    fn captured(&self) -> u64 {
        self.captured.load(Ordering::SeqCst)
    }

    fn picture(&self) -> I420Buffer {
        let number = self.captured.fetch_add(1, Ordering::SeqCst) + 1;
        let FrameSize { width, height } = self.size();
        let mut picture = I420Buffer::new_black(width, height);
        let stride = picture.strides().0 as usize;
        stamp::paint(picture.data_mut().0, stride, width, height, number);
        picture
    }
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

    fn program_sound(&self, id: u64) -> Option<Arc<dyn SoundSource>> {
        TestScreens::default().program_sound(id)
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

    fn sound(&self) -> Option<ShareSound> {
        Some(ShareSound {
            of: SoundOf::Computer,
            source: Arc::new(Tone { hz: 440.0 }),
        })
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        // Not for ever: a test that fails would wait for it.
        let until = Instant::now() + T;
        let (goes_on, answers) = (Arc::new(()), self.answers.clone());
        let wanted = Arc::downgrade(&goes_on);
        std::thread::spawn(move || {
            while wanted.strong_count() > 0 {
                out.frame(self.picture());
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        while !answers.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(Capture::new(goes_on))
    }
}

/// The highest number of the [`SlowToAnswer`] pictures that came; 0: none did.
#[derive(Clone, Default)]
struct Newest(Arc<AtomicU64>);

impl Newest {
    fn frames(&self) -> ShareFrames {
        let newest = self.0.clone();
        ShareFrames::new(move |frame| {
            if let Some(number) = stamp::read_frame(&frame) {
                newest.fetch_max(number, Ordering::SeqCst);
            }
        })
    }

    fn number(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

type Starting = tokio::task::JoinHandle<Result<ShareStarted, CallError>>;

/// Ada, who shares what is [`SlowToAnswer`], and you in the same call.
struct Stage {
    _turn: Turn,
    screens: SlowToAnswer,
    ada: Placed,
    you: Placed,
}

impl Stage {
    async fn set() -> Option<Stage> {
        Self::through(None).await
    }

    /// With LiveKit's signalling at `url` for Ada.
    async fn through(url: Option<&str>) -> Option<Stage> {
        let media = livekit()?;
        let turn = turn().await;
        let channel = ChannelId::new();
        let sources = [
            MediaSource::ScreenShare,
            MediaSource::ScreenShareAudio,
            MediaSource::SecondScreen,
        ];
        let mut pass = pass(&media, channel, &sources);
        if let Some(url) = url {
            pass.url = url.to_owned();
        }
        let you = placed_in(channel, silent()).await?;
        let screens = SlowToAnswer::default();
        let ada = placed_sharing(media, channel, pass, silent(), Arc::new(screens.clone())).await;
        Some(Stage {
            _turn: turn,
            screens,
            ada,
            you,
        })
    }

    fn share(&self, slot: ShareSlot) -> Starting {
        tokio::spawn(self.ada.call.share(slot, SCREEN, true))
    }

    fn is_mine(&self, slot: ShareSlot) -> bool {
        !self.ada.sids(source_of(slot)).is_empty()
    }

    /// How many of Ada's shares in `slot` LiveKit tells you of.
    fn theirs(&self, slot: ShareSlot) -> usize {
        self.sids_for_you(slot).len()
    }

    fn sids_for_you(&self, slot: ShareSlot) -> Vec<TrackSid> {
        let people = self.you.call.room.remote_participants();
        let all = people.values().flat_map(|p| p.track_publications());
        all.filter(|(_, track)| track.source() == source_of(slot))
            .map(|(sid, _)| sid)
            .collect()
    }

    async fn is_gone_for_you(&self, slot: ShareSlot) -> bool {
        eventually(async || self.theirs(slot) == 0).await
    }

    /// Whether a share in `slot` comes up, you see what it captures, and it goes with Stop.
    async fn the_next_works(&self, slot: ShareSlot) {
        self.screens.answer(true);
        self.goes_on_to_work(slot, self.share(slot)).await;
    }

    async fn goes_on_to_work(&self, slot: ShareSlot, next: Starting) {
        let seen = Newest::default();
        let me = self.ada.call.room.local_participant().identity();
        let next = tokio::time::timeout(T, next).await.expect("not stuck");
        next.unwrap().expect("the next one starts");
        // What is opened is the share that is known of then.
        let known = async || self.sids_for_you(slot) == self.ada.sids(source_of(slot));
        assert!(eventually(known).await, "{slot:?}: the next one is there");
        let before = self.screens.captured();
        self.you.call.watch(me.as_str(), slot, seen.frames());
        let comes = eventually(async || seen.number() > before).await;
        assert!(comes, "{slot:?}: the next one is seen");
        assert_eq!(self.theirs(slot), 1, "{slot:?}: and only that");
        self.ada.call.stop_sharing(slot).await;
        assert!(!self.is_mine(slot), "{slot:?}");
        assert!(self.is_gone_for_you(slot).await, "{slot:?}");
        self.you.call.unwatch(me.as_str(), slot);
    }

    async fn over(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.ada.call).hang_up().await;
    }
}

async fn is_cancelled(starting: Starting) {
    let ended = tokio::time::timeout(T, starting).await.expect("not stuck");
    let ended = ended.unwrap();
    assert!(matches!(ended, Err(CallError::ShareCancelled)), "{ended:?}");
}

/// Nothing captured after Stop, that is. Pictures from before it that waited to be sent may
/// come yet.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_seen_after_stop_while_the_capture_is_still_starting() {
    let Some(stage) = Stage::set().await else {
        return;
    };
    let (ada, you, screens) = (&stage.ada, &stage.you, &stage.screens);
    let name = ada.call.room.local_participant().identity().to_string();
    let FrameSize { width, height } = screens.size();
    for slot in ShareSlot::BOTH {
        screens.answer(false);
        // Ada's own view gets what goes out, as it does: however long the way to you is.
        let (sent, seen) = (Newest::default(), Newest::default());
        let every_one = PreviewSize {
            width,
            height,
            fps: 1000,
        };
        ada.call.preview(slot, Some((every_one, sent.frames())));
        let starting = stage.share(slot);
        you.call.watch(&name, slot, seen.frames());
        // Of what's captured: a source gives black ones until then.
        assert!(eventually(async || seen.number() > 0).await, "{slot:?}");

        let stopped = ada.call.stop_sharing(slot);
        let before = screens.captured();
        assert!(sent.number() > 0, "{slot:?}: Ada sees it too");
        // Neither waits for the answer, which comes further down.
        let stopped = tokio::time::timeout(T / 2, stopped).await;
        stopped.expect("done before the start answers");
        assert!(!stage.is_mine(slot), "{slot:?}");
        assert!(stage.is_gone_for_you(slot).await, "{slot:?}");
        // The capture goes on giving pictures.
        let some_more = async || screens.captured() > before + 20;
        assert!(eventually(some_more).await, "{slot:?}");
        assert!(
            !starting.is_finished(),
            "{slot:?}: the start hasn't answered"
        );

        screens.answer(true);
        is_cancelled(starting).await;
        assert!(!stage.is_mine(slot), "{slot:?}");
        for (newest, whose) in [(sent, "sent"), (seen, "seen")] {
            let after = newest.number().saturating_sub(before);
            assert_eq!(after, 0, "{slot:?}: {whose}, captured after Stop");
        }
        you.call.unwatch(&name, slot);
        stage.the_next_works(slot).await;
    }
    stage.over().await;
}

/// How many moments of a start are tried, from before its first step to past its last.
const MOMENTS: u32 = 12;

/// Another is asked for right after Stop, in the same slot and then in the other.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_at_any_moment_of_its_start_a_share_is_gone_and_the_next_works() {
    let Some(stage) = Stage::set().await else {
        return;
    };
    stage.screens.answer(true);
    for (slot, next) in [
        (ShareSlot::First, ShareSlot::First),
        (ShareSlot::Second, ShareSlot::First),
        (ShareSlot::Second, ShareSlot::Second),
    ] {
        let from = Instant::now();
        stage.share(slot).await.unwrap().unwrap();
        let whole = from.elapsed();
        stage.ada.call.stop_sharing(slot).await;
        for moment in 0..MOMENTS {
            let starting = stage.share(slot);
            tokio::time::sleep(whole * moment / (MOMENTS - 2)).await;
            let stopped = stage.ada.call.stop_sharing(slot);
            let another = stage.share(next);
            tokio::time::timeout(T, stopped).await.expect("not stuck");
            // It may have been up already.
            let ended = tokio::time::timeout(T, starting).await.expect("not stuck");
            let ended = ended.unwrap();
            assert!(
                matches!(ended, Ok(_) | Err(CallError::ShareCancelled)),
                "{moment}: {ended:?}"
            );
            stage.goes_on_to_work(next, another).await;
            for slot in ShareSlot::BOTH {
                assert!(!stage.is_mine(slot), "{moment}: {slot:?}");
                assert!(stage.is_gone_for_you(slot).await, "{moment}: {slot:?}");
            }
        }
    }
    stage.over().await;
}

/// The media server knows of the track, and Ada's app doesn't yet.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_while_its_announced_a_share_never_goes_in() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let stage = Stage::through(Some(&relay.url)).await.expect("LiveKit");
    for slot in ShareSlot::BOTH {
        stage.screens.answer(false);
        relay.hold_announced(0);
        let starting = stage.share(slot);
        assert!(eventually(async || relay.announced_so_far() == 1).await);
        let stopped = tokio::spawn(stage.ada.call.stop_sharing(slot));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!stopped.is_finished(), "{slot:?}: it may still go in");
        relay.let_announced(usize::MAX);
        let stopped = tokio::time::timeout(T, stopped).await;
        stopped.expect("not stuck").unwrap();
        assert!(!stage.is_mine(slot), "{slot:?}");
        is_cancelled(starting).await;
        assert!(stage.is_gone_for_you(slot).await, "{slot:?}");
        stage.the_next_works(slot).await;
    }
    stage.over().await;
}

/// Both Stop and the start take the track out then.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_just_as_its_start_answers_a_share_is_gone() {
    let Some(stage) = Stage::set().await else {
        return;
    };
    for round in 0..20 {
        let slot = ShareSlot::BOTH[round % 2];
        stage.screens.answer(false);
        let before = stage.screens.captured();
        let starting = stage.share(slot);
        assert!(eventually(async || stage.screens.captured() > before).await);
        let stopped = match round % 4 < 2 {
            true => {
                stage.screens.answer(true);
                stage.ada.call.stop_sharing(slot)
            }
            false => {
                let stopped = stage.ada.call.stop_sharing(slot);
                stage.screens.answer(true);
                stopped
            }
        };
        let (stopped, ()) = tokio::join!(tokio::time::timeout(T, stopped), is_cancelled(starting));
        stopped.expect("not stuck");
        assert!(!stage.is_mine(slot), "{round}");
        assert!(stage.is_gone_for_you(slot).await, "{round}");
    }
    for slot in ShareSlot::BOTH {
        stage.the_next_works(slot).await;
    }
    stage.over().await;
}

/// The SDK takes every track out and puts it back in then.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_during_a_full_reconnect_a_starting_share_doesnt_come_back() {
    let Some(stage) = Stage::set().await else {
        return;
    };
    let is_up = |p: &Placed| p.call.room.connection_state() == ConnectionState::Connected;
    for round in 0..6 {
        let slot = ShareSlot::BOTH[round % 2];
        stage.screens.answer(false);
        stage.ada.wait(is_up).await;
        let starting = stage.share(slot);
        assert!(eventually(async || stage.is_mine(slot)).await, "{round}");
        let before = stage.ada.sids(source_of(slot));
        stage.ada.reconnect_in_full().await;
        // At once, while it's out of the room, and as it's back.
        if round >= 2 {
            let sids = |p: &Placed| p.sids(source_of(slot));
            stage.ada.wait(|p| sids(p) != before).await;
            if round >= 4 {
                stage.ada.wait(|p| !sids(p).is_empty()).await;
            }
        }
        let stopped = stage.ada.call.stop_sharing(slot);
        tokio::time::timeout(T, stopped).await.expect("not stuck");
        stage.ada.wait(is_up).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!stage.is_mine(slot), "{round}: before the start answers");
        assert!(stage.is_gone_for_you(slot).await, "{round}");
        stage.screens.answer(true);
        is_cancelled(starting).await;
        stage.the_next_works(slot).await;
    }
    stage.over().await;
}

/// What only sounds is a share of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_programs_sound_goes_on_when_a_starting_share_is_stopped() {
    let Some(stage) = Stage::set().await else {
        return;
    };
    stage.ada.call.share_only_sound(PROGRAM).await.unwrap();
    let sounds = || stage.ada.sids(TrackSource::ScreenshareAudio);
    assert!(eventually(async || sounds().len() == 1).await);
    let before = sounds();
    let starting = stage.share(ShareSlot::First);
    assert!(eventually(async || stage.is_mine(ShareSlot::First)).await);
    stage.ada.call.stop_sharing(ShareSlot::First).await;
    assert!(!stage.is_mine(ShareSlot::First));
    assert_eq!(sounds(), before, "goes on");
    stage.screens.answer(true);
    is_cancelled(starting).await;
    assert_eq!(sounds(), before, "goes on");
    stage.the_next_works(ShareSlot::First).await;
    stage.over().await;
}

/// The one before had its sound on, and it's asked for again while the next starts.
#[tokio::test(flavor = "multi_thread")]
async fn no_sound_is_left_of_a_starting_share_that_is_stopped() {
    let Some(stage) = Stage::set().await else {
        return;
    };
    let call = &stage.ada.call;
    let sounds = || stage.ada.sids(TrackSource::ScreenshareAudio).len();
    for round in 0..3 {
        stage.screens.answer(true);
        stage.share(ShareSlot::First).await.unwrap().unwrap();
        assert_eq!(sounds(), 0, "{round}: off until it's turned on");
        call.share_sound(true, 0);
        assert!(eventually(async || sounds() == 1).await, "{round}");

        stage.screens.answer(false);
        let before = stage.screens.captured();
        let starting = stage.share(ShareSlot::First);
        call.share_sound(true, 0);
        let under_way =
            async || stage.screens.captured() > before + 5 && stage.is_mine(ShareSlot::First);
        assert!(eventually(under_way).await, "{round}");
        call.share_sound(true, 0);
        let stopped = tokio::time::timeout(T / 2, call.stop_sharing(ShareSlot::First)).await;
        stopped.expect("done before the start answers");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(sounds(), 0, "{round}: before the start answers");
        assert!(!stage.is_mine(ShareSlot::First), "{round}");
        stage.screens.answer(true);
        is_cancelled(starting).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(sounds(), 0, "{round}: after");
    }
    stage.the_next_works(ShareSlot::First).await;
    stage.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hung_up_right_after_stop_nothing_is_left_starting() {
    for slot in ShareSlot::BOTH {
        let Some(stage) = Stage::set().await else {
            return;
        };
        let starting = stage.share(slot);
        assert!(eventually(async || stage.theirs(slot) == 1).await);
        let stopped = stage.ada.call.stop_sharing(slot);
        let hung_up = tokio::time::timeout(T, Box::new(stage.ada.call).hang_up());
        hung_up.await.expect("not stuck");
        tokio::time::timeout(T, stopped).await.expect("not stuck");
        stage.screens.answer(true);
        is_cancelled(starting).await;
        let people = || stage.you.call.room.remote_participants().len();
        assert!(eventually(async || people() == 0).await, "{slot:?}");
        // Its capture ends with it.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let before = stage.screens.captured();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(stage.screens.captured(), before, "{slot:?}: captured on");
        Box::new(stage.you.call).hang_up().await;
    }
}
