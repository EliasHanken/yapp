//! The sharing side: opens its own test window (moving bars, a big frame counter and a
//! time code), captures that window and nothing else, and publishes it to the spike's
//! LiveKit as a screen share.
//!
//! ```text
//! share --capture sck|sdk|none --fps 30|60 --codec h264|vp8 --seconds 40 [--display N]
//!       [--content gpui|layers]
//! ```
//!
//! `--content layers` draws the same test content with Core Animation layers on a timer
//! (src/layers.rs) instead of GPUI, which stops drawing while the screen is locked.
//!
//! - `sck`: our own ScreenCaptureKit stream on this window (src/sck.rs), NV12
//!   `CVPixelBuffer`s straight to libwebrtc as native buffers.
//! - `sdk`: the SDK's `DesktopCapturer` (libwebrtc's window capturer), BGRA frames
//!   converted to I420 on the CPU.
//! - `none`: the window only, no capture and no LiveKit: the baseline to subtract.
//!
//! The window is 960×540 points: 1920×1080 pixels on a Retina display. It floats above
//! other windows (macOS stops drawing covered windows) and doesn't take focus.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use gpui::{
    App, Bounds, Context, Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb, size,
};
use livekit::options::{TrackPublishOptions, VideoCodec, VideoEncoding};
use livekit::prelude::*;
#[cfg(feature = "sdk-capturer")]
use livekit::webrtc::desktop_capturer::{DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions};
#[cfg(feature = "sdk-capturer")]
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::prelude::*;
use livekit::webrtc::stats::RtcStats;
use livekit::webrtc::video_source::native::NativeVideoSource;
use objc2::msg_send;
use objc2::runtime::AnyObject;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use screen_capture_spike as spike;
#[cfg(feature = "sck-capturer")]
use screen_capture_spike::sck;

/// Frames the test window has drawn, for the log (a covered or asleep display draws none).
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// What keeps a capture running (ScreenCaptureKit's stream); the SDK path owns a thread.
#[cfg(feature = "sck-capturer")]
type HeldCapture = sck::Capture;
#[cfg(not(feature = "sck-capturer"))]
type HeldCapture = ();

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

#[derive(Clone)]
struct Config {
    capture: String,
    content: String,
    fps: u32,
    codec: String,
    seconds: u64,
    display: Option<usize>,
    url: String,
}

struct TestPattern {
    frames: u64,
    started: Instant,
}

impl Render for TestPattern {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.frames += 1;
        DRAWN.fetch_add(1, Ordering::Relaxed);
        window.request_animation_frame();
        let ms = spike::now_ms();
        let cells = spike::encode(ms);
        let view = window.viewport_size();
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        let t = self.started.elapsed().as_secs_f32();

        // Moving bars: content that changes everywhere, every frame, like a video or a scroll.
        let bars = (0..8).map(move |i| {
            let x = (t * 240.0 + i as f32 * w / 8.0) % w;
            let colors = [0xe0533d, 0xe7a33e, 0x5bb974, 0x3d8fe0, 0x9b6be0, 0xe05bb9, 0x3dc9e0, 0xc9e03d];
            div().absolute().left(px(x)).top(px(h * 0.2)).w(px(w / 32.0)).h(px(h * 0.8)).bg(rgb(colors[i]))
        });
        let band = div()
            .absolute()
            .left(px(w * spike::BAND_LEFT))
            .top(px(h * spike::BAND_TOP))
            .w(px(w * (spike::BAND_RIGHT - spike::BAND_LEFT)))
            .h(px(h * (spike::BAND_BOTTOM - spike::BAND_TOP)))
            .flex()
            .flex_row()
            .children(cells.into_iter().map(|white| {
                div().flex_1().h_full().bg(if white { rgb(0xffffff) } else { rgb(0x000000) })
            }));
        let secs = ms / 1000 % 86_400;
        let label = format!(
            "frame {:>6}   {:02}:{:02}:{:02}.{:03} UTC",
            self.frames,
            secs / 3600,
            secs / 60 % 60,
            secs % 60,
            ms % 1000
        );
        div()
            .size_full()
            .relative()
            .bg(rgb(0x1c1c1e))
            .children(bars)
            .child(band)
            .child(
                div()
                    .absolute()
                    .left(px(w * 0.04))
                    .top(px(h * 0.42))
                    .text_size(px(h * 0.09))
                    .font_family("Menlo")
                    .text_color(rgb(0xffffff))
                    .bg(rgb(0x000000))
                    .px(px(12.0))
                    .child(label),
            )
    }
}

fn main() -> Result<()> {
    let config = Config {
        capture: spike::arg("--capture").unwrap_or_else(|| "sck".into()),
        content: spike::arg("--content").unwrap_or_else(|| "gpui".into()),
        fps: spike::arg("--fps").map(|s| s.parse()).transpose()?.unwrap_or(30),
        codec: spike::arg("--codec").unwrap_or_else(|| "h264".into()),
        seconds: spike::arg("--seconds").map(|s| s.parse()).transpose()?.unwrap_or(40),
        display: spike::arg("--display").map(|s| s.parse()).transpose()?,
        url: spike::arg("--url").unwrap_or_else(|| spike::DEFAULT_URL.into()),
    };
    if !["sck", "sdk", "none"].contains(&config.capture.as_str()) {
        bail!("--capture is sck, sdk or none");
    }
    eprintln!("share: pid {} screen recording preflight: {}", std::process::id(), screen_capture_spike::preflight());
    // Keep App Nap away: with the screen locked (or the app hidden) macOS naps a background
    // app after about 30 s and its timers slow to a few a second. An SCStream holds this off
    // by itself; the SDK path and the window-only baseline don't. A real share should hold
    // an activity like this for as long as it runs.
    let _activity = objc2_foundation::NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        objc2_foundation::NSActivityOptions::UserInitiated | objc2_foundation::NSActivityOptions::LatencyCritical,
        &objc2_foundation::NSString::from_str("sharing a window"),
    );

    gpui_platform::application().run(move |cx: &mut App| {
        let displays = cx.displays();
        for (i, d) in displays.iter().enumerate() {
            eprintln!("share: display {}: {:?}", i + 1, d.bounds());
        }
        if config.content == "layers" {
            let mtm = objc2::MainThreadMarker::new().expect("main thread");
            let mut layers = screen_capture_spike::layers::LayerWindow::open(mtm, config.display, config.capture != "sdk");
            let window_id = layers.window_id();
            eprintln!("share: layer window {window_id} at scale {}", layers.backing_scale());
            let config = config.clone();
            std::thread::spawn(move || {
                let code = match run(config, window_id) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("share: error: {e:#}");
                        1
                    }
                };
                std::process::exit(code);
            });
            let started = Instant::now();
            let executor = cx.background_executor().clone();
            cx.spawn(async move |_| {
                loop {
                    // 120 updates a second: content that changes on every display refresh.
                    executor.timer(Duration::from_micros(8_333)).await;
                    layers.tick(started.elapsed().as_secs_f64());
                    DRAWN.fetch_add(1, Ordering::Relaxed);
                }
            })
            .detach();
            return;
        }
        let display = config.display.and_then(|n| displays.get(n.wrapping_sub(1))).map(|d| d.id());
        let bounds = Bounds::centered(display, size(px(960.0), px(540.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            kind: WindowKind::PopUp,
            is_resizable: false,
            display_id: display,
            // Draw every frame even though the window isn't focused (the default is 30 fps).
            inactive_frame_interval: None,
            low_power_frame_interval: None,
            ..Default::default()
        };
        let config = config.clone();
        cx.open_window(options, move |window, cx| {
            let window_id = own_window_id(window).expect("an AppKit window");
            eprintln!(
                "share: window {window_id}, {:?} points at scale {}",
                window.viewport_size(),
                window.scale_factor()
            );
            std::thread::spawn(move || {
                if let Err(e) = run(config, window_id) {
                    eprintln!("share: error: {e:#}");
                    std::process::exit(1);
                }
                std::process::exit(0);
            });
            cx.new(|_| TestPattern { frames: 0, started: Instant::now() })
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}

/// The CGWindowID (NSWindow's windowNumber) of a window this process created.
fn own_window_id(window: &Window) -> Option<u32> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let view = handle.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: a live NSView of our own window, on the main thread.
    unsafe {
        let ns_window: *mut AnyObject = msg_send![&*view, window];
        let number: isize = msg_send![&*ns_window, windowNumber];
        u32::try_from(number).ok()
    }
}

fn run(config: Config, window_id: u32) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async move {
        // Let the window draw before capturing it.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        if config.capture == "none" {
            eprintln!("share: baseline: window only for {} s", config.seconds);
            let mut last_drawn = DRAWN.load(Ordering::Relaxed);
            for second in 1..=config.seconds {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let d = DRAWN.load(Ordering::Relaxed);
                eprintln!("share: t={second:>3}s window drew {:>4} fps", d - last_drawn);
                last_drawn = d;
            }
            return Ok(());
        }

        let token = spike::token("sharer", spike::ROOM, true);
        let (room, _events) = Room::connect(&config.url, &token, RoomOptions::default())
            .await
            .context("connecting to LiveKit")?;
        let source = NativeVideoSource::new(VideoResolution { width: WIDTH, height: HEIGHT }, true);
        let track = LocalVideoTrack::create_video_track("screen", RtcVideoSource::Native(source.clone()));
        let (codec, bitrate) = match (config.codec.as_str(), config.fps) {
            ("vp8", 60) => (VideoCodec::VP8, 6_000_000),
            ("vp8", _) => (VideoCodec::VP8, 4_000_000),
            (_, 60) => (VideoCodec::H264, 6_000_000),
            _ => (VideoCodec::H264, 4_000_000),
        };
        let options = TrackPublishOptions {
            source: TrackSource::Screenshare,
            video_codec: codec,
            video_encoding: Some(VideoEncoding { max_bitrate: bitrate, max_framerate: f64::from(config.fps) }),
            simulcast: false,
            ..Default::default()
        };
        let publication = room
            .local_participant()
            .publish_track(LocalTrack::Video(track.clone()), options)
            .await
            .context("publishing")?;
        eprintln!("share: published {:?} at {} fps, max {} bit/s", codec, config.fps, bitrate);

        let captured = Arc::new(AtomicU64::new(0));
        let cpu_us = Arc::new(AtomicU64::new(0));
        let started = Instant::now();
        let _capture: Option<HeldCapture> = match config.capture.as_str() {
            #[cfg(feature = "sck-capturer")]
            "sck" => {
                let (source, captured) = (source.clone(), captured.clone());
                let capture = sck::start(
                    window_id,
                    WIDTH as usize,
                    HEIGHT as usize,
                    config.fps as i32,
                    Box::new(move |pixel_buffer| {
                        // libwebrtc takes over one reference (it releases it), so hand it ours.
                        let raw = objc2_core_foundation::CFRetained::into_raw(pixel_buffer);
                        // SAFETY: a valid CVPixelBuffer whose +1 reference we give away.
                        let buffer = unsafe { livekit::webrtc::video_frame::native::NativeBuffer::from_cv_pixel_buffer(raw.as_ptr().cast()) };
                        let frame = VideoFrame {
                            rotation: VideoRotation::VideoRotation0,
                            timestamp_us: 0,
                            frame_metadata: None,
                            buffer,
                        };
                        source.capture_frame(&frame);
                        captured.fetch_add(1, Ordering::Relaxed);
                    }),
                )?;
                Some(capture)
            }
            #[cfg(feature = "sdk-capturer")]
            "sdk" => {
                let (source, captured, cpu_us) = (source.clone(), captured.clone(), cpu_us.clone());
                let fps = config.fps;
                std::thread::spawn(move || sdk_capture(window_id, fps, source, captured, cpu_us));
                None
            }
            other => bail!("capture {other} is not built in (feature sdk-capturer)"),
        };

        let (mut last, mut last_drawn) = (0, DRAWN.load(Ordering::Relaxed));
        for second in 1..=config.seconds {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let (n, d) = (captured.load(Ordering::Relaxed), DRAWN.load(Ordering::Relaxed));
            eprintln!("share: t={second:>3}s captured {:>4} fps, window drew {:>4} fps", n - last, d - last_drawn);
            (last, last_drawn) = (n, d);
        }
        let elapsed = started.elapsed().as_secs_f64();
        let n = captured.load(Ordering::Relaxed);
        let mut summary = serde_json::json!({
            "capture": config.capture,
            "codec": config.codec,
            "fps_target": config.fps,
            "captured_frames": n,
            "captured_fps": n as f64 / elapsed,
        });
        if config.capture == "sdk" && n > 0 {
            summary["sdk_capture_and_convert_ms_per_frame"] =
                serde_json::json!(cpu_us.load(Ordering::Relaxed) as f64 / n as f64 / 1000.0);
        }
        for stat in track.get_stats().await.unwrap_or_default() {
            if let RtcStats::OutboundRtp(o) = stat {
                let out = &o.outbound;
                summary["encoder"] = out.encoder_implementation.clone().into();
                summary["power_efficient_encoder"] = out.power_efficient_encoder.into();
                summary["frames_encoded"] = out.frames_encoded.into();
                summary["frames_sent"] = out.frames_sent.into();
                summary["key_frames"] = out.key_frames_encoded.into();
                summary["encode_ms_per_frame"] =
                    (out.total_encode_time * 1000.0 / f64::from(out.frames_encoded.max(1))).into();
                summary["sent_resolution"] = format!("{}x{}", out.frame_width, out.frame_height).into();
                summary["sent_fps_now"] = out.frames_per_second.into();
                summary["bitrate_kbps_avg"] = (o.sent.bytes_sent as f64 * 8.0 / elapsed / 1000.0).into();
                summary["quality_limitation"] = format!("{:?}", out.quality_limitation_reason).into();
                summary["quality_limitation_durations"] =
                    serde_json::to_value(&out.quality_limitation_durations).unwrap_or_default();
            }
        }
        println!("{}", serde_json::to_string_pretty(&summary)?);
        let _ = room.local_participant().unpublish_track(&publication.sid()).await;
        room.close().await.ok();
        Ok(())
    })
}

#[cfg(feature = "sdk-capturer")]
/// The SDK's capturer on our window: libwebrtc's window capturer, which is pull based,
/// so we ask for a frame every 1/fps s.
fn sdk_capture(window_id: u32, fps: u32, source: NativeVideoSource, captured: Arc<AtomicU64>, cpu_us: Arc<AtomicU64>) {
    let mut options = DesktopCapturerOptions::new(DesktopCaptureSourceType::Window);
    options.set_include_cursor(false);
    options.set_sck_system_picker(false);
    let Some(mut capturer) = DesktopCapturer::new(options) else {
        eprintln!("share: the SDK could not create a window capturer");
        std::process::exit(1);
    };
    // The SDK only selects a source from its own list. We look for our own window id in it
    // and never print, store or capture any other entry.
    let Some(ours) = capturer.get_source_list().into_iter().find(|s| s.id() == u64::from(window_id)) else {
        eprintln!("share: refusing: window {window_id} is not in the SDK's list");
        std::process::exit(1);
    };
    let mut i420 = Some(I420Buffer::new(WIDTH, HEIGHT));
    let mut first = true;
    let callback_captured = captured.clone();
    capturer.start_capture(Some(ours), move |result| {
        let frame = match result {
            Ok(frame) => frame,
            Err(e) => {
                eprintln!("share: sdk capture error {e:?}");
                return;
            }
        };
        let (w, h) = (frame.width() as u32, frame.height() as u32);
        if first {
            eprintln!("share: sdk frames are {w}x{h}, stride {}", frame.stride());
            first = false;
        }
        let mut buffer = i420.take().filter(|b| b.width() == w && b.height() == h).unwrap_or_else(|| I420Buffer::new(w, h));
        let (sy, su, sv) = buffer.strides();
        let (y, u, v) = buffer.data_mut();
        // libwebrtc's DesktopFrame is BGRA in memory, which libyuv calls ARGB.
        yuv_helper::argb_to_i420(frame.data(), frame.stride(), y, sy, u, su, v, sv, w as i32, h as i32);
        let video = VideoFrame { rotation: VideoRotation::VideoRotation0, timestamp_us: 0, frame_metadata: None, buffer };
        source.capture_frame(&video);
        i420 = Some(video.buffer);
        callback_captured.fetch_add(1, Ordering::Relaxed);
    });
    let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut next = Instant::now();
    loop {
        // The window capturer grabs and calls back inside capture_frame, so this times the
        // grab and the conversion together.
        let t0 = Instant::now();
        capturer.capture_frame();
        cpu_us.fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
        next += interval;
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        } else {
            next = Instant::now();
        }
    }
}
