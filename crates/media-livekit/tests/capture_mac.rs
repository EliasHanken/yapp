//! ScreenCaptureKit for real (macOS): the test opens a window of its own, shares it
//! through [`ScreenCaptureKit`], and checks that its frames reach a video track at the
//! window's size, that closing the window ends the share by itself, and that its last picture
//! may not be sent again while it's minimised or hidden. And that one with text that stands still
//! is sent anew, and sharper, once more of it can be used.
//!
//! It only ever captures windows of its own, found through this process's own shareable
//! content, which needs no Screen Recording permission. It puts a window on screen, so it
//! runs only when asked:
//!
//! ```sh
//! YAPP_TEST_SCREEN_CAPTURE=1 cargo test -p yapp-media-livekit --test capture_mac
//! ```
//!
//! AppKit wants the main thread, so this test has its own `main` (no test harness): the
//! main thread keeps the window changing while another thread does the test.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
fn main() {
    if lists() {
        return;
    }
    if std::env::var_os("YAPP_TEST_SCREEN_CAPTURE").is_none() {
        eprintln!(
            "capture_mac: skipped; set YAPP_TEST_SCREEN_CAPTURE=1 to open a window and capture it"
        );
        return;
    }
    mac::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    lists();
}

/// Asked with `--list`, as Rust's own harness is, it names no test: it runs by hand only.
fn lists() -> bool {
    let asked = std::env::args().any(|arg| arg == "--list");
    if asked {
        println!("0 tests, 0 benchmarks");
    }
    asked
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // AppKit set-up on the main thread; each block says why it is sound.
mod mac {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use futures_util::StreamExt as _;
    use livekit::prelude::*;
    use livekit::webrtc::prelude::{RtcVideoSource, VideoBuffer as _, VideoResolution};
    use livekit::webrtc::video_source::native::NativeVideoSource;
    use livekit::webrtc::video_stream::native::NativeVideoStream;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSTextField,
        NSWindow, NSWindowStyleMask,
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSDate, NSRunLoop, NSString};
    use yapp_client_core::call::{CaptureEnd, ShareTarget};
    use yapp_media_livekit::capture::mac::ScreenCaptureKit;
    use yapp_media_livekit::capture::{Capture, FrameOut, FrameSize, ScreenSource};

    /// The window, in points.
    const POINTS: (f64, f64) = (640.0, 360.0);

    /// What the test thread asks of the main thread.
    #[derive(Default)]
    struct Shared {
        close_window: AtomicBool,
        /// Nothing in the window changes.
        still: AtomicBool,
        ask: Mutex<Option<Ask>>,
        done: AtomicBool,
        failed: AtomicBool,
        window_id: AtomicU32,
        /// The one with text, in which nothing ever changes.
        page_id: AtomicU32,
        /// Put that one away, or bring it back.
        page_away: AtomicBool,
        scale: Mutex<f64>,
    }

    #[derive(Debug, Clone, Copy)]
    enum Ask {
        Minimise,
        Restore,
        HideApp,
        ShowApp,
        /// What many apps do when their window is closed.
        PutAway,
        BringBack,
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        // No Dock icon and no menu bar of its own.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let mut window = Some(open_window(mtm));
        let shared = Arc::new(Shared::default());
        let opened = window.as_ref().unwrap();
        shared
            .window_id
            .store(opened.windowNumber() as u32, Ordering::SeqCst);
        *shared.scale.lock().unwrap() = opened.backingScaleFactor();
        let page = open_page(mtm);
        (shared.page_id).store(page.windowNumber() as u32, Ordering::SeqCst);
        let mut page_away = false;

        let test = {
            let shared = shared.clone();
            thread::spawn(move || {
                let passed = std::panic::catch_unwind(|| test(&shared)).is_ok();
                shared.failed.store(!passed, Ordering::SeqCst);
                shared.done.store(true, Ordering::SeqCst);
            })
        };

        // Keep the window changing, so there are frames to capture, until the test is
        // over.
        let mut tick = 0u32;
        while !shared.done.load(Ordering::SeqCst) {
            if shared.close_window.load(Ordering::SeqCst)
                && let Some(window) = window.take()
            {
                // Closed and let go, as an app closes a window for good.
                window.close();
            }
            if page_away != shared.page_away.load(Ordering::SeqCst) {
                page_away = !page_away;
                match page_away {
                    true => page.orderOut(None),
                    false => page.orderFrontRegardless(),
                }
            }
            if let Some(window) = &window
                && let Some(ask) = shared.ask.lock().unwrap().take()
            {
                match ask {
                    Ask::Minimise => window.miniaturize(None),
                    Ask::Restore => window.deminiaturize(None),
                    Ask::HideApp => app.hide(None),
                    Ask::ShowApp => app.unhideWithoutActivation(),
                    Ask::PutAway => window.orderOut(None),
                    Ask::BringBack => window.orderFrontRegardless(),
                }
            }
            if let Some(window) = &window
                && !shared.still.load(Ordering::SeqCst)
            {
                tick += 1;
                let v = f64::from(tick % 60) / 60.0;
                window.setBackgroundColor(Some(&NSColor::colorWithRed_green_blue_alpha(
                    v,
                    0.4,
                    1.0 - v,
                    1.0,
                )));
                window.display();
            }
            let until = NSDate::dateWithTimeIntervalSinceNow(1.0 / 60.0);
            NSRunLoop::currentRunLoop().runUntilDate(&until);
        }
        test.join().unwrap();
        if shared.failed.load(Ordering::SeqCst) {
            eprintln!("capture_mac: FAILED");
            std::process::exit(1);
        }
        eprintln!("capture_mac: ok");
    }

    fn open_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
        let frame = CGRect::new(CGPoint::new(80.0, 80.0), CGSize::new(POINTS.0, POINTS.1));
        // SAFETY: AppKit set-up on the main thread with valid arguments; the window is
        // kept (not released when closed) for as long as `run` holds it.
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                frame,
                NSWindowStyleMask::Titled | NSWindowStyleMask::Miniaturizable,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window.setTitle(&NSString::from_str("YAPP capture test"));
            window.orderFrontRegardless();
            window
        }
    }

    /// The page in points: larger than 1080 lines on every Mac.
    const PAGE: (f64, f64) = (2560.0, 1440.0);

    /// Small text all over, mostly outside of the screen: a window is captured whole.
    fn open_page(mtm: MainThreadMarker) -> Retained<NSWindow> {
        let at = CGPoint::new(300.0 - PAGE.0, 200.0 - PAGE.1);
        // SAFETY: as for `open_window`.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                CGRect::new(at, CGSize::new(PAGE.0, PAGE.1)),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setBackgroundColor(Some(&NSColor::whiteColor()));
        window.setIgnoresMouseEvents(true);
        let words = "Each word of this stands still, and has to be easy to read. ".repeat(600);
        let text = NSTextField::wrappingLabelWithString(&NSString::from_str(&words), mtm);
        text.setTextColor(Some(&NSColor::blackColor()));
        text.setFrame(CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(PAGE.0, PAGE.1),
        ));
        window.contentView().unwrap().addSubview(&text);
        window.orderFrontRegardless();
        window.display();
        window
    }

    /// How light each dot of a picture is.
    struct Picture {
        size: FrameSize,
        light: Vec<u8>,
    }

    impl Picture {
        /// How much its dots differ from those of `other`, scaled to its size.
        fn from(&self, other: &Picture) -> f64 {
            let (w, h) = (self.size.width as usize, self.size.height as usize);
            let (ow, oh) = (other.size.width as usize, other.size.height as usize);
            let all = (0..w * h).map(|at| {
                let (x, y) = (at % w * ow / w, at / w * oh / h);
                f64::from(self.light[at].abs_diff(other.light[y * ow + x]))
            });
            all.sum::<f64>() / (w * h) as f64
        }
    }

    struct Captured {
        out: FrameOut,
        frames: NativeVideoStream,
        _capture: Capture,
    }

    impl Captured {
        fn start(window: u64, most: FrameSize) -> Captured {
            let opened = ScreenCaptureKit
                .open(ShareTarget::Window(window), true, &|| true)
                .expect("our own window opens without Screen Recording");
            let resolution = VideoResolution {
                width: most.width,
                height: most.height,
            };
            let source = NativeVideoSource::new(resolution, true);
            let track = LocalVideoTrack::create_video_track(
                "screen",
                RtcVideoSource::Native(source.clone()),
            );
            let frames = NativeVideoStream::new(track.rtc_track());
            let out = FrameOut::new(source, most, |_| {});
            let _capture = opened.start(out.clone()).expect("capture starts");
            Captured {
                out,
                frames,
                _capture,
            }
        }

        /// All pictures until none came for a second, and when each did.
        async fn all(&mut self) -> Vec<(Duration, Picture)> {
            let (from, mut all) = (Instant::now(), Vec::new());
            while let Ok(Some(frame)) =
                tokio::time::timeout(Duration::from_secs(1), self.frames.next()).await
            {
                let picture = frame.buffer.to_i420();
                let size = FrameSize {
                    width: picture.width(),
                    height: picture.height(),
                };
                let (stride, width) = (picture.strides().0 as usize, size.width as usize);
                let rows = picture.data().0.chunks(stride);
                let light = rows.flat_map(|row| &row[..width]).copied().collect();
                all.push((from.elapsed(), Picture { size, light }));
                assert!(
                    from.elapsed() < Duration::from_secs(10),
                    "it doesn't stand still"
                );
            }
            all
        }
    }

    /// Nothing in the page changes, so each picture is one that ScreenCaptureKit sent because it
    /// was told another size.
    async fn resizes(shared: &Shared) {
        let page = u64::from(shared.page_id.load(Ordering::SeqCst));
        let of = |width, height| FrameSize { width, height };
        let (small, large) = (of(1920, 1080), of(2560, 1440));
        let last = |what: &str, all: Vec<(Duration, Picture)>| {
            let each = all.iter().map(|(at, p)| (at.as_millis(), p.size.height));
            let each: Vec<_> = each.collect();
            eprintln!("capture_mac: text that stands still, {what}: (ms, lines) {each:?}");
            all.into_iter().last().expect("a picture came").1
        };
        let mut captured = Captured::start(page, small);
        let before = last("1080 lines", captured.all().await);
        assert_eq!(before.size, small);
        captured.out.resize(large, 60);
        let larger = last("then 1440", captured.all().await);
        assert_eq!(larger.size, large);

        let mut anew = Captured::start(page, large);
        let fresh = last("1440 from the start", anew.all().await);
        drop(anew);
        let (scaled, sent) = (fresh.from(&before), fresh.from(&larger));
        eprintln!("capture_mac: off by {sent:.2} from that, scaled up it would be {scaled:.2}");
        assert!(
            sent < 1.0 && scaled > 10.0,
            "as sharp as one that began large"
        );

        captured.out.resize(small, 30);
        assert_eq!(last("then 1080", captured.all().await).size, small);
        for size in [large, small, large] {
            captured.out.resize(size, 60);
        }
        let ends = last("up, down and up at once", captured.all().await);
        assert_eq!(ends.size, large);

        // What was put away isn't sent again because of it.
        shared.page_away.store(true, Ordering::SeqCst);
        captured.all().await;
        captured.out.resize(small, 60);
        assert!(captured.all().await.is_empty(), "it's put away");
        assert!(!captured.out.rests());
        shared.page_away.store(false, Ordering::SeqCst);
        assert_eq!(last("back", captured.all().await).size, small);
        assert!(captured.out.rests());
    }

    fn test(shared: &Shared) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let window = u64::from(shared.window_id.load(Ordering::SeqCst));
            let scale = *shared.scale.lock().unwrap();
            // A window has a size for ScreenCaptureKit once it's on screen.
            std::thread::sleep(Duration::from_millis(500));
            resizes(shared).await;
            let opened = ScreenCaptureKit
                .open(ShareTarget::Window(window), true, &|| true)
                .expect("our own window opens without Screen Recording");
            let size = opened.size();
            eprintln!(
                "capture_mac: window {window} is {}x{} pixels",
                size.width, size.height
            );
            // The content, in pixels: the title bar may or may not be counted.
            assert_eq!(size.width, (POINTS.0 * scale) as u32);
            assert!(size.height >= (POINTS.1 * scale) as u32);

            let resolution = VideoResolution {
                width: size.width,
                height: size.height,
            };
            let source = NativeVideoSource::new(resolution, true);
            let track = LocalVideoTrack::create_video_track(
                "screen",
                RtcVideoSource::Native(source.clone()),
            );
            let mut frames = NativeVideoStream::new(track.rtc_track());
            let (ended_tx, mut ended) = tokio::sync::mpsc::unbounded_channel();
            let out = FrameOut::new(source, size, move |why| {
                let _ = ended_tx.send(why);
            });
            let rests = out.clone();
            let capture = opened.start(out).expect("capture starts");

            let started = Instant::now();
            let first = tokio::time::timeout(Duration::from_secs(10), frames.next())
                .await
                .expect("a first frame within 10 s")
                .expect("the stream is open");
            eprintln!(
                "capture_mac: first frame {}x{} after {:?}",
                first.buffer.width(),
                first.buffer.height(),
                started.elapsed()
            );
            assert_eq!(
                (first.buffer.width(), first.buffer.height()),
                (size.width, size.height),
                "frames at the window's size"
            );
            let counting = Instant::now();
            let mut count = 0u32;
            while counting.elapsed() < Duration::from_secs(2) {
                if tokio::time::timeout(Duration::from_millis(500), frames.next())
                    .await
                    .is_ok()
                {
                    count += 1;
                }
            }
            eprintln!("capture_mac: {count} frames in 2 s");
            assert!(count > 10, "frames keep coming while the window changes");

            // One that keeps changing may hand over a picture just as it goes.
            for (still, how) in [(false, "changing"), (true, "still")] {
                shared.still.store(still, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(1)).await;
                for (ask, in_sight) in [
                    (Ask::Minimise, false),
                    (Ask::Restore, true),
                    (Ask::HideApp, false),
                    (Ask::ShowApp, true),
                    (Ask::PutAway, false),
                    (Ask::BringBack, true),
                ] {
                    assert_eq!(rests.rests(), !in_sight, "before {ask:?}, {how}");
                    // What's left of before. A window that keeps changing always has more.
                    let draining = Instant::now();
                    while draining.elapsed() < Duration::from_millis(200)
                        && let Ok(Some(_)) =
                            tokio::time::timeout(Duration::from_millis(50), frames.next()).await
                    {}
                    *shared.ask.lock().unwrap() = Some(ask);
                    let asked = Instant::now();
                    let (mut came, mut said) = (Vec::new(), None);
                    while asked.elapsed() < Duration::from_secs(3) {
                        let next = tokio::time::timeout(Duration::from_millis(20), frames.next());
                        if let Ok(Some(_)) = next.await {
                            came.push(asked.elapsed().as_millis());
                        }
                        if said.is_none() && rests.rests() == in_sight {
                            said = Some(asked.elapsed());
                        }
                    }
                    let (count, last) = (came.len(), came.last());
                    eprintln!(
                        "capture_mac: {how}, {ask:?}: known after {said:?}; {count} frames, the last after {last:?} ms"
                    );
                    assert_eq!(rests.rests(), in_sight, "after {ask:?}, {how}");
                }
            }

            shared.close_window.store(true, Ordering::SeqCst);
            let why = tokio::time::timeout(Duration::from_secs(5), ended.recv())
                .await
                .expect("closing the window ends the capture within 5 s");
            eprintln!("capture_mac: closing the window ended it: {why:?}");
            assert_eq!(why, Some(CaptureEnd::SourceClosed));
            drop(capture);
        });
    }
}
