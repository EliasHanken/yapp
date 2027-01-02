//! Showing something else in a share that is on, through a real LiveKit: who watches goes on
//! watching, the new picture comes at its own size, and nothing of the old one after it. The
//! windows are made up: nothing on screen is read.
#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

use crate::support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::I420Buffer;
use sqlx::PgPool;
use support::{Stack, eventually, livekit};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    CaptureEnd, Picture, ScreenShare, ShareError, ShareFrame, ShareId, SharePicking, ShareStop,
    ShareSupport, ShareTarget,
};
use yapp_domain::ChannelId;
use yapp_media_livekit::capture::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource,
};
use yapp_protocol::share::ShareSlot;

/// Small and dark.
const DARK: ShareTarget = ShareTarget::Window(1);
/// Another like it.
const DARK_TOO: ShareTarget = ShareTarget::Window(5);
/// A whole screen, light.
const LIGHT: ShareTarget = ShareTarget::Screen(2);
/// Open, and never a picture of it: as one that is minimized.
const NO_PICTURE: ShareTarget = ShareTarget::Window(3);
/// Closes as its capture starts.
const CLOSES: ShareTarget = ShareTarget::Window(4);
/// Is being picked until that's called off.
const PICKING: ShareTarget = ShareTarget::SystemPicker;

/// The made-up windows, and how many of them are captured now.
#[derive(Clone, Debug, Default)]
struct Windows {
    captured: Arc<AtomicUsize>,
    picking: Arc<AtomicBool>,
}

impl ScreenSource for Windows {
    fn support(&self) -> ShareSupport {
        ShareSupport {
            picking: SharePicking::List,
            system_audio: false,
            picker_closes: true,
            leaves_app_out: false,
        }
    }

    fn open(
        &self,
        target: ShareTarget,
        _: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        if target == PICKING {
            self.picking.store(true, Ordering::SeqCst);
            while wanted() {
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(CaptureError::Cancelled);
        }
        Ok(Box::new(Window {
            target,
            captured: self.captured.clone(),
        }))
    }
}

struct Window {
    target: ShareTarget,
    captured: Arc<AtomicUsize>,
}

/// Ends the painting.
struct Painting {
    over: Arc<AtomicBool>,
    captured: Arc<AtomicUsize>,
}

impl Drop for Painting {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        self.captured.fetch_sub(1, Ordering::SeqCst);
    }
}

impl OpenSource for Window {
    fn size(&self) -> FrameSize {
        let (width, height) = match self.target {
            LIGHT => (1920, 1080),
            _ => (640, 360),
        };
        FrameSize { width, height }
    }

    fn shows_this_app(&self) -> bool {
        self.target == LIGHT
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        self.captured.fetch_add(1, Ordering::SeqCst);
        let over = Arc::new(AtomicBool::new(false));
        let painting = Painting {
            over: over.clone(),
            captured: self.captured.clone(),
        };
        let brightness = match self.target {
            DARK | DARK_TOO => Some(40),
            LIGHT => Some(220),
            _ => None,
        };
        if self.target == CLOSES {
            out.ended(CaptureEnd::SourceClosed);
        }
        if let Some(brightness) = brightness {
            let FrameSize { width, height } = out.size();
            std::thread::spawn(move || {
                while !over.load(Ordering::SeqCst) {
                    let mut picture = I420Buffer::new(width, height);
                    let (y, u, v) = picture.data_mut();
                    y.fill(brightness);
                    u.fill(128);
                    v.fill(128);
                    out.frame(picture);
                    std::thread::sleep(Duration::from_millis(33));
                }
            });
        }
        Ok(Capture::new(painting))
    }
}

/// Whether the picture is of [`LIGHT`], by its middle.
fn is_light(frame: &ShareFrame) -> bool {
    let (x, y) = (frame.width as usize / 2, frame.height as usize / 2);
    match &frame.picture {
        Picture::Bgra(bytes) => bytes[(y * frame.width as usize + x) * 4 + 1] > 128,
        #[cfg(target_os = "macos")]
        Picture::Native(_) => {
            use objc2_core_video::*;
            let pixels = yapp_media_livekit::pixel_buffer(frame).expect("the decoder's own");
            // SAFETY: read between locking and unlocking, inside the first plane.
            unsafe {
                CVPixelBufferLockBaseAddress(&pixels, CVPixelBufferLockFlags::ReadOnly);
                let row = CVPixelBufferGetBytesPerRowOfPlane(&pixels, 0);
                let plane = CVPixelBufferGetBaseAddressOfPlane(&pixels, 0).cast::<u8>();
                let light = *plane.add(y * row + x) > 128;
                CVPixelBufferUnlockBaseAddress(&pixels, CVPixelBufferLockFlags::ReadOnly);
                light
            }
        }
        #[cfg(not(target_os = "macos"))]
        Picture::Native(_) => panic!("only macOS has its own"),
    }
}

/// Whether `who` sees that the share `of` is on.
fn shows(who: &ClientHandle, lounge: ChannelId, of: ShareId) -> bool {
    let seats = who.voice_in(lounge);
    let seat = seats.iter().find(|seat| seat.user_id == of.user);
    seat.is_some_and(|seat| seat.share(of.slot).is_some())
}

/// What comes of the share `of`, picture by picture: whether it's light, and how wide.
struct Seen(
    Arc<Mutex<Vec<(Instant, bool, u32)>>>,
    tokio::task::JoinHandle<()>,
);

impl Seen {
    fn by(who: &ClientHandle, of: ShareId) -> Seen {
        let seen: Arc<Mutex<Vec<_>>> = Arc::default();
        let (who, list) = (who.clone(), seen.clone());
        let looking = tokio::spawn(async move {
            loop {
                if let Some(frame) = who.share_frame(of) {
                    let now = (Instant::now(), is_light(&frame), frame.width);
                    list.lock().unwrap().push(now);
                }
                tokio::time::sleep(Duration::from_millis(3)).await;
            }
        });
        Seen(seen, looking)
    }

    /// It comes to be light, or dark, and as wide as that.
    async fn comes(&self, light: bool, wide: u32) -> bool {
        let last = || self.0.lock().unwrap().last().copied();
        eventually(|| async { last().is_some_and(|(_, l, w)| (l, w) == (light, wide)) }).await
    }

    /// How often it went from light to dark or back.
    fn changes(&self) -> usize {
        let seen = self.0.lock().unwrap();
        seen.windows(2).filter(|two| two[0].1 != two[1].1).count()
    }

    fn widest_gap(&self) -> Duration {
        let seen = self.0.lock().unwrap();
        let gaps = seen.windows(2).map(|two| two[1].0 - two[0].0);
        gaps.max().unwrap_or_default()
    }
}

impl Drop for Seen {
    fn drop(&mut self) {
        self.1.abort();
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_watches_goes_on_watching_and_sees_nothing_old_after_the_new(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let windows = Windows::default();
    let a = stack
        .sign_in_sharing("alice", 440.0, Arc::new(windows.clone()))
        .await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let (alice, bob) = (&a.client, &b.client);
    for (slot, window) in ShareSlot::BOTH.into_iter().zip([DARK, DARK_TOO]) {
        alice.start_share(slot, window).await.unwrap();
    }
    let shares = ShareId::both(a.id);
    let on = || shares.iter().all(|of| shows(bob, lounge, *of));
    assert!(eventually(|| async { on() }).await);
    for of in shares {
        bob.watch_share(of);
    }
    let [first, second] = shares.map(|of| Seen::by(bob, of));
    assert!(first.comes(false, 640).await && second.comes(false, 640).await);

    // From a small window to a whole screen and back.
    alice.switch_share(ShareSlot::First, LIGHT).await.unwrap();
    assert_eq!(alice.your_share(ShareSlot::First), ScreenShare::On(LIGHT));
    assert!(alice.your_share_shows_this_app(ShareSlot::First));
    assert!(first.comes(true, 1920).await, "at its own size");
    alice.switch_share(ShareSlot::First, DARK).await.unwrap();
    assert!(!alice.your_share_shows_this_app(ShareSlot::First));
    assert!(first.comes(false, 640).await);
    assert_eq!(first.changes(), 2, "nothing of the one before came late");
    assert_eq!(second.changes(), 0, "the other goes on");
    alice.switch_share(ShareSlot::Second, LIGHT).await.unwrap();
    assert!(second.comes(true, 1920).await);
    assert_eq!((first.changes(), second.changes()), (2, 1));
    assert_eq!(windows.captured.load(Ordering::SeqCst), 2, "one for each");
    assert_eq!(bob.watched_shares().len(), 2, "never closed");
    eprintln!(
        "the longest the picture stood still: {:?} and {:?}",
        first.widest_gap(),
        second.widest_gap()
    );
    stack.shutdown(vec![a, b]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_cant_be_shown_leaves_the_share_and_stopping_ends_it_at_once(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let windows = Windows::default();
    let a = stack
        .sign_in_sharing("alice", 440.0, Arc::new(windows.clone()))
        .await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let (alice, bob) = (&a.client, &b.client);
    alice.share_screen(DARK).await.unwrap();
    let of = ShareId::from(a.id);
    assert!(eventually(|| async { shows(bob, lounge, of) }).await);
    bob.watch_share(of);
    let seen = Seen::by(bob, of);
    assert!(seen.comes(false, 640).await);

    for (other, why) in [(NO_PICTURE, "no picture"), (CLOSES, "isn't there")] {
        let refused = alice.switch_share(ShareSlot::First, other).await;
        let says = matches!(&refused, Err(ShareError::Failed(says)) if says.contains(why));
        assert!(says, "{refused:?}");
        assert_eq!(alice.screen_share(), ScreenShare::On(DARK));
        assert_eq!(windows.captured.load(Ordering::SeqCst), 1);
    }
    let before = seen.0.lock().unwrap().len();
    let more = || async { seen.0.lock().unwrap().len() > before + 5 };
    assert!(eventually(more).await, "it goes on");

    // Stopped while something else is being picked.
    let switching = tokio::spawn(alice.switch_share(ShareSlot::First, PICKING));
    let picking = || async { windows.picking.load(Ordering::SeqCst) };
    assert!(eventually(picking).await);
    alice.stop_screen_share().await;
    assert_eq!(windows.captured.load(Ordering::SeqCst), 0);
    assert_eq!(switching.await.unwrap(), Err(ShareError::Stopped));
    assert_eq!(alice.screen_share(), ScreenShare::Stopped(ShareStop::You));
    assert!(eventually(|| async { !shows(bob, lounge, of) }).await);
    assert_eq!(seen.changes(), 0);
    stack.shutdown(vec![a, b]).await;
}
