//! Showing something else in a share that is on, when it doesn't go as planned: stopped, called
//! off, asked for twice, or ending by itself meanwhile. Nothing on screen is read: the sources
//! here do as they're told.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use livekit::webrtc::prelude::I420Buffer;
use tokio::time::Instant;
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::reconnect_tests::{Placed, T, Turn, livekit, pass, placed_sharing, turn};
use super::*;
use crate::capture::sound::{ShareSound, SoundOut, SoundSource};
use crate::capture::{Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource};
use crate::{Headless, Pace};

/// Gives a picture at once, and has a sound.
const SHOWN: ShareTarget = ShareTarget::Screen(1);
/// The same, another.
const OTHER: ShareTarget = ShareTarget::Screen(2);
/// Gives none until it's told to.
const SILENT: ShareTarget = ShareTarget::Window(3);
/// Gives one, and then fails to start.
const BREAKS: ShareTarget = ShareTarget::Window(4);
/// The system says that it started only once it [`Sources::answers`].
const STUCK: ShareTarget = ShareTarget::Window(5);
/// The same, with a picture at once.
const LATE: ShareTarget = ShareTarget::Window(6);

/// A switch that waits for nothing any more is over well before its limit is.
const SOON: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
struct Sources {
    /// Where the last capture of each sends its pictures.
    outs: Mutex<Vec<(ShareTarget, FrameOut)>>,
    answers: AtomicBool,
    pictures: Arc<AtomicUsize>,
    sounds: Arc<AtomicUsize>,
    /// A sound was stopped while something was locked that a callback of the system needs.
    stopped_locked: AtomicBool,
}

/// Counts for as long as it's captured.
struct Runs(Arc<AtomicUsize>);

impl Runs {
    fn of(count: &Arc<AtomicUsize>) -> Runs {
        count.fetch_add(1, Ordering::SeqCst);
        Runs(count.clone())
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug)]
struct Told(Arc<Sources>);

struct Opened(Arc<Sources>, ShareTarget);

struct Hum(Arc<Sources>);

/// A sound being captured. The system may wait for its callbacks as it stops: for a picture, and
/// for word of the sound.
struct Hums(Arc<Sources>, SoundOut, Option<Runs>);

impl Drop for Hums {
    fn drop(&mut self) {
        let (through, gets) = std::sync::mpsc::channel();
        let (sources, out) = (self.0.clone(), self.1.clone());
        std::thread::spawn(move || {
            out.unheard(None);
            let outs = sources.outs.lock().unwrap().clone();
            for (target, out) in outs {
                if ![SILENT, STUCK].contains(&target) {
                    picture(&out);
                }
            }
            let _ = through.send(());
        });
        if gets.recv_timeout(SOON).is_err() {
            self.0.stopped_locked.store(true, Ordering::SeqCst);
        }
        self.2 = None;
    }
}

/// Looks at the end of each test whether that went well.
struct NothingLocked(Arc<Sources>);

impl Drop for NothingLocked {
    fn drop(&mut self) {
        let locked = self.0.stopped_locked.load(Ordering::SeqCst);
        assert!(
            std::thread::panicking() || !locked,
            "stopped with a lock held"
        );
    }
}

impl SoundSource for Hum {
    fn start(&self, out: SoundOut) -> Result<Capture, CaptureError> {
        let runs = Runs::of(&self.0.sounds);
        Ok(Capture::new(Hums(self.0.clone(), out, Some(runs))))
    }
}

impl ScreenSource for Told {
    fn support(&self) -> yapp_client_core::call::ShareSupport {
        crate::capture::TestScreens::default().support()
    }

    fn open(
        &self,
        target: ShareTarget,
        _: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Ok(Box::new(Opened(self.0.clone(), target)))
    }

    fn program_sound(&self, _: u64) -> Option<Arc<dyn SoundSource>> {
        Some(Arc::new(Hum(self.0.clone())))
    }
}

fn picture(out: &FrameOut) {
    let FrameSize { width, height } = out.size();
    out.frame(I420Buffer::new(width, height));
}

impl OpenSource for Opened {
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
            of: yapp_client_core::call::SoundOf::Computer,
            source: Arc::new(Hum(self.0.clone())),
        })
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let Opened(sources, target) = *self;
        if ![SILENT, STUCK].contains(&target) {
            picture(&out);
        }
        sources.outs.lock().unwrap().push((target, out));
        // Not for ever: a test that fails would wait for it.
        let by = Instant::now() + T;
        while [STUCK, LATE].contains(&target)
            && !sources.answers.load(Ordering::SeqCst)
            && Instant::now() < by
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        match target {
            BREAKS => Err(CaptureError::Failed("it broke".into())),
            _ => Ok(Capture::new(Runs::of(&sources.pictures))),
        }
    }
}

async fn until(what: &str, is: impl Fn() -> bool) {
    let by = Instant::now() + T;
    while !is() {
        assert!(Instant::now() < by, "{what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

struct Sharing {
    _turn: Turn,
    _nothing_locked: NothingLocked,
    sources: Arc<Sources>,
    ada: Placed,
}

/// Ada shares [`SHOWN`] with its sound. `None` without a LiveKit.
async fn sharing() -> Option<Sharing> {
    let turn = turn().await;
    let media = livekit()?;
    let channel = ChannelId::new();
    let sources = [
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
    ];
    let pass = pass(&media, channel, &sources);
    let sources = Arc::new(Sources::default());
    let audio = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    };
    let screens = Arc::new(Told(sources.clone()));
    let ada = placed_sharing(media, channel, pass, audio, screens).await;
    ada.call.share(ShareSlot::First, SHOWN, true).await.unwrap();
    ada.call.share_sound(true, 0);
    let sharing = Sharing {
        _turn: turn,
        _nothing_locked: NothingLocked(sources.clone()),
        sources,
        ada,
    };
    until("its sound is captured", || sharing.sounds() == 1).await;
    Some(sharing)
}

impl Sharing {
    fn sounds(&self) -> usize {
        self.sources.sounds.load(Ordering::SeqCst)
    }

    fn pictures(&self) -> usize {
        self.sources.pictures.load(Ordering::SeqCst)
    }

    /// Asks for `target`, and waits until it's captured, or was.
    async fn switches(
        &self,
        target: ShareTarget,
    ) -> tokio::task::JoinHandle<Result<(), CallError>> {
        let before = self.sources.outs.lock().unwrap().len();
        let switch = self.ada.call.switch_share(ShareSlot::First, target, true);
        let switch = tokio::spawn(switch);
        let started = || self.sources.outs.lock().unwrap().len() > before;
        until("it is captured", started).await;
        switch
    }

    /// Where the last capture of `target` sends its pictures.
    fn out(&self, target: ShareTarget) -> FrameOut {
        let outs = self.sources.outs.lock().unwrap();
        let mut outs = outs.iter().rev();
        outs.find(|(of, _)| *of == target)
            .expect("started")
            .1
            .clone()
    }

    /// What the call was told of the share itself since the last look.
    fn told(&mut self) -> Vec<String> {
        let mut told = Vec::new();
        while let Ok(event) = self.ada.heard.try_recv() {
            match event {
                CallEvent::ShareSwitched(_, target, _) => told.push(format!("shows {target:?}")),
                CallEvent::ShareEnded(_, why) => told.push(format!("ended {why:?}")),
                _ => {}
            }
        }
        told
    }
}

async fn soon<R>(what: impl Future<Output = R>) -> R {
    (tokio::time::timeout(SOON, what).await).expect("nothing waits for a picture any more")
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_while_another_is_on_its_way_ends_picture_and_sound_at_once() {
    let Some(mut o) = sharing().await else { return };
    let switch = o.switches(SILENT).await;
    assert_eq!((o.pictures(), o.sounds()), (2, 1));
    // Asked for, and not waited for.
    let stopped = o.ada.call.stop_sharing(ShareSlot::First);
    assert_eq!(o.sounds(), 0, "nobody hears it any more");
    assert!(o.pictures() < 2, "nor sees it");
    picture(&o.out(SILENT));
    soon(stopped).await;
    let ended = soon(switch).await.unwrap();
    assert!(matches!(ended, Err(CallError::ShareCancelled)), "{ended:?}");
    assert_eq!(o.pictures(), 0);
    assert_eq!(o.told(), [""; 0], "the one it never showed isn't told of");
    Box::new(o.ada.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_takes_the_share_out_while_the_system_doesnt_answer_for_another() {
    let Some(mut o) = sharing().await else { return };
    let sent = |o: &Sharing| o.ada.sids(TrackSource::Screenshare).len();
    let switch = o.switches(STUCK).await;
    assert_eq!(sent(&o), 1);
    soon(o.ada.call.stop_sharing(ShareSlot::First)).await;
    assert_eq!((sent(&o), o.pictures()), (0, 0));
    // One asked for next isn't taken out with it.
    let next = tokio::spawn(o.ada.call.share(ShareSlot::First, SHOWN, true));
    o.sources.answers.store(true, Ordering::SeqCst);
    let ended = soon(switch).await.unwrap();
    assert!(matches!(ended, Err(CallError::ShareCancelled)), "{ended:?}");
    soon(next).await.unwrap().unwrap();
    assert_eq!((sent(&o), o.pictures()), (1, 1));
    assert_eq!(o.told(), [""; 0]);
    Box::new(o.ada.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_switches_the_last_is_shown_and_the_first_never() {
    let Some(mut o) = sharing().await else { return };
    let first = o.switches(SILENT).await;
    let last = o.ada.call.switch_share(ShareSlot::First, OTHER, true);
    picture(&o.out(SILENT));
    soon(last).await.unwrap();
    let first = soon(first).await.unwrap();
    assert!(matches!(first, Err(CallError::ShareCancelled)), "{first:?}");
    assert_eq!(o.told(), [format!("shows {OTHER:?}")]);
    assert_eq!(o.pictures(), 1);
    assert_eq!(o.sounds(), 0, "off until it's asked for");
    Box::new(o.ada.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_called_off_leaves_the_old_one_with_its_sound() {
    let Some(mut o) = sharing().await else { return };
    let switch = o.switches(SILENT).await;
    switch.abort();
    until("the new one is captured no more", || o.pictures() == 1).await;
    picture(&o.out(SILENT));
    assert_eq!((o.pictures(), o.sounds()), (1, 1));
    assert_eq!(o.told(), [""; 0]);
    // And the next one goes well.
    let next = o.ada.call.switch_share(ShareSlot::First, OTHER, true);
    soon(next).await.unwrap();
    assert_eq!(o.told(), [format!("shows {OTHER:?}")]);
    Box::new(o.ada.call).hang_up().await;
}

/// The screen locks, or the window closes, while you pick another.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_ends_by_itself_doesnt_come_back_as_another() {
    let Some(mut o) = sharing().await else { return };
    let switch = o.switches(SILENT).await;
    o.out(SHOWN).ended(CaptureEnd::Stopped);
    picture(&o.out(SILENT));
    let ended = soon(switch).await.unwrap();
    assert!(matches!(ended, Err(CallError::ShareCancelled)), "{ended:?}");
    assert_eq!(o.told(), ["ended Stopped"]);
    // As the app does once it hears that.
    soon(o.ada.call.stop_sharing(ShareSlot::First)).await;
    assert_eq!((o.pictures(), o.sounds()), (0, 0));
    Box::new(o.ada.call).hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_seen_by_everyone_that_nothing_captures_ends_the_share() {
    let Some(mut o) = sharing().await else { return };
    let switch = o.switches(BREAKS).await;
    let failed = soon(switch).await.unwrap();
    assert!(matches!(failed, Err(CallError::Share(_))), "{failed:?}");
    let told = o.told();
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[0], format!("shows {BREAKS:?}"));
    assert!(told[1].starts_with("ended Failed"), "{told:?}");
    assert_eq!((o.pictures(), o.sounds()), (0, 0));
    Box::new(o.ada.call).hang_up().await;
}

/// A program's sound is shared for itself: it goes on when the share is stopped or switched, and
/// ends with a stop of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_programs_sound_ends_with_its_own_stop_and_not_with_the_shares() {
    let Some(o) = sharing().await else { return };
    // In place of the share's.
    o.ada.call.share_only_sound(1).await.unwrap();
    until("only the program is heard", || o.sounds() == 1).await;
    let next = o.ada.call.switch_share(ShareSlot::First, OTHER, true);
    soon(next).await.unwrap();
    assert_eq!(o.sounds(), 1, "the switch is of the picture");
    let stopped = o.ada.call.stop_sharing(ShareSlot::First);
    assert_eq!(o.sounds(), 1);
    soon(stopped).await;
    assert_eq!((o.pictures(), o.sounds()), (0, 1), "still shared");
    o.ada.call.stop_only_sound();
    assert_eq!(o.sounds(), 0, "at once");
    Box::new(o.ada.call).hang_up().await;
}

/// Whoever shares is told what everyone sees as soon as they do.
#[tokio::test(flavor = "multi_thread")]
async fn it_is_told_with_its_first_picture_however_late_the_system_answers() {
    for stops in [false, true] {
        let Some(mut o) = sharing().await else { return };
        let switch = o.switches(LATE).await;
        until("the old one is captured no more", || o.pictures() == 0).await;
        assert_eq!(o.sounds(), 0, "nor heard");
        let mut told = Vec::new();
        let by = Instant::now() + SOON;
        while told.is_empty() && Instant::now() < by {
            told = o.told();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(told, [format!("shows {LATE:?}")]);
        assert!(!switch.is_finished(), "the system hasn't answered");
        if stops {
            soon(o.ada.call.stop_sharing(ShareSlot::First)).await;
        }
        o.sources.answers.store(true, Ordering::SeqCst);
        let ended = soon(switch).await.unwrap();
        assert_eq!(ended.is_ok(), !stops, "{ended:?}");
        assert_eq!(o.pictures(), usize::from(!stops));
        assert_eq!(o.told(), [""; 0]);
        Box::new(o.ada.call).hang_up().await;
    }
}

/// You press it for the sound of the one before, just as the new one comes.
#[tokio::test(flavor = "multi_thread")]
async fn a_word_about_the_sound_of_the_one_before_doesnt_count_for_the_new_one() {
    let Some(o) = sharing().await else { return };
    let next = o.ada.call.switch_share(ShareSlot::First, OTHER, true);
    soon(next).await.unwrap();
    o.ada.call.share_sound(true, 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(o.sounds(), 0);
    o.ada.call.share_sound(true, 1);
    until("the new one's is captured", || o.sounds() == 1).await;
    // And with the next share it's counted from the start.
    soon(o.ada.call.stop_sharing(ShareSlot::First)).await;
    (o.ada.call.share(ShareSlot::First, SHOWN, true).await).unwrap();
    o.ada.call.share_sound(true, 0);
    until("the next one's is captured", || o.sounds() == 1).await;
    Box::new(o.ada.call).hang_up().await;
}

/// As when macOS's picker means its stream, and that can't be started anew.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_cant_go_on_while_another_comes_leaves_it_to_that_one() {
    let failed = || CaptureEnd::Failed("it couldn't go on".into());
    let Some(mut o) = sharing().await else { return };
    let switch = o.switches(SILENT).await;
    o.out(SHOWN).ended(failed());
    assert_eq!(o.told(), [""; 0], "the other is on its way");
    picture(&o.out(SILENT));
    soon(switch).await.unwrap().unwrap();
    assert_eq!(o.told(), [format!("shows {SILENT:?}")]);
    assert_eq!(o.pictures(), 1);

    // Called off, there's nothing left to show.
    o.sources.answers.store(true, Ordering::SeqCst);
    let switch = o.switches(STUCK).await;
    o.out(SILENT).ended(failed());
    switch.abort();
    let by = Instant::now() + SOON;
    let mut told = Vec::new();
    while told.is_empty() && Instant::now() < by {
        told = o.told();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(told, [format!("ended {:?}", failed())]);
    Box::new(o.ada.call).hang_up().await;
}

/// Each time it's the new one's, and what was captured before is stopped with nothing locked.
#[tokio::test(flavor = "multi_thread")]
async fn the_sound_goes_on_again_after_each_of_two_switches() {
    let Some(o) = sharing().await else { return };
    for (nth, target) in [(1, OTHER), (2, SHOWN)] {
        let next = o.ada.call.switch_share(ShareSlot::First, target, true);
        soon(next).await.unwrap();
        until("the one before is silent", || o.sounds() == 0).await;
        o.ada.call.share_sound(true, nth);
        until("it's captured", || o.sounds() == 1).await;
    }
    // A program's sound takes its place, and the other way round.
    o.ada.call.share_only_sound(1).await.unwrap();
    until("only the program is heard", || o.sounds() == 1).await;
    o.ada.call.share_sound(true, 2);
    until("it's the share's again", || o.sounds() == 1).await;
    Box::new(o.ada.call).hang_up().await;
}
