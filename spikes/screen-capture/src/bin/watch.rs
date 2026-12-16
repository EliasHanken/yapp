//! The watching side: joins the spike's room, receives the screen share, reads the time
//! code from every frame, and reports delay, frame rate, gaps and libwebrtc's own
//! receive stats. With `--window` it also draws the share in a GPUI window, either with
//! GPUI's `surface` element (the decoder's `CVPixelBuffer`, no copy) or as an image
//! (converted to BGRA on the CPU each frame), and measures delay up to drawing.
//!
//! ```text
//! watch --fps 30|60 --seconds 30 [--window [--draw surface|image] [--display N]]
//!       [--out result.json] [--save-frames DIR] [--metal-check]
//! ```

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use futures_util::StreamExt;
use gpui::{
    App, Bounds, Context, ObjectFit, RenderImage, Window, WindowBounds, WindowKind, WindowOptions, div, img,
    prelude::*, px, rgb, size, surface,
};
use livekit::prelude::*;
use livekit::webrtc::prelude::*;
use livekit::webrtc::stats::RtcStats;
use livekit::webrtc::video_stream::native::NativeVideoStream;
use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidthOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use screen_capture_spike as spike;

#[derive(Clone)]
struct Config {
    fps: u32,
    seconds: u64,
    window: bool,
    draw: String,
    display: Option<usize>,
    out: Option<String>,
    save_frames: Option<String>,
    metal_check: bool,
    url: String,
}

/// What the network side hands the window: the newest frame only.
enum Picture {
    Surface(CFRetained<CVPixelBuffer>),
    Bgra { data: Vec<u8>, width: u32, height: u32 },
}

// SAFETY: a CVPixelBuffer is reference counted and thread safe to retain and release;
// we only read it after the decoder is done with it.
unsafe impl Send for Picture {}

#[derive(Default)]
struct Shared {
    latest: Option<(u64, Option<u64>, Picture)>, // (seq, time code, picture)
    seq: u64,
    display_delays: Vec<f64>,
    drawn: u64,
    convert_us: u64,
    converted: u64,
}

struct Viewer {
    shared: Arc<Mutex<Shared>>,
    shown: u64,
    current: Option<Current>,
}

enum Current {
    Surface(CFRetained<CVPixelBuffer>),
    Image(Arc<RenderImage>),
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        window.request_animation_frame();
        let mut shared = self.shared.lock().expect("lock");
        if shared.seq != self.shown
            && let Some((seq, code, picture)) = shared.latest.take()
        {
            self.shown = seq;
            if let Some(ts) = code {
                let delay = spike::now_ms() as f64 - ts as f64;
                shared.display_delays.push(delay);
            }
            shared.drawn += 1;
            let next = match picture {
                Picture::Surface(pb) => Current::Surface(pb),
                Picture::Bgra { data, width, height } => {
                    let buffer = image::RgbaImage::from_raw(width, height, data).expect("frame size");
                    Current::Image(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
                }
            };
            // Images live in GPUI's atlas until dropped; without this, memory grows per frame.
            if let Some(Current::Image(old)) = self.current.replace(next) {
                let _ = window.drop_image(old);
            }
        }
        drop(shared);
        let body = match &self.current {
            Some(Current::Surface(pb)) => {
                div().size_full().child(surface(pb.clone()).object_fit(ObjectFit::Contain).size_full())
            }
            Some(Current::Image(image)) => {
                div().size_full().child(img(image.clone()).object_fit(ObjectFit::Contain).size_full())
            }
            None => div().size_full().child("waiting for the share…"),
        };
        div().size_full().bg(rgb(0x000000)).text_color(rgb(0xffffff)).child(body)
    }
}

fn main() -> Result<()> {
    let config = Config {
        fps: spike::arg("--fps").map(|s| s.parse()).transpose()?.unwrap_or(30),
        seconds: spike::arg("--seconds").map(|s| s.parse()).transpose()?.unwrap_or(30),
        window: spike::flag("--window"),
        draw: spike::arg("--draw").unwrap_or_else(|| "surface".into()),
        display: spike::arg("--display").map(|s| s.parse()).transpose()?,
        out: spike::arg("--out"),
        save_frames: spike::arg("--save-frames"),
        metal_check: spike::flag("--metal-check"),
        url: spike::arg("--url").unwrap_or_else(|| spike::DEFAULT_URL.into()),
    };
    eprintln!("watch: pid {}", std::process::id());
    let shared = Arc::new(Mutex::new(Shared::default()));
    if !config.window {
        return receive(config, None);
    }
    gpui_platform::application().run(move |cx: &mut App| {
        let displays = cx.displays();
        let display = config.display.and_then(|n| displays.get(n.wrapping_sub(1))).map(|d| d.id());
        let bounds = Bounds::centered(display, size(px(960.0), px(540.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            kind: WindowKind::PopUp,
            display_id: display,
            inactive_frame_interval: None,
            low_power_frame_interval: None,
            ..Default::default()
        };
        let (config, shared) = (config.clone(), shared.clone());
        cx.open_window(options, move |window, cx| {
            eprintln!("watch: window {:?} points at scale {}", window.viewport_size(), window.scale_factor());
            let net_shared = shared.clone();
            std::thread::spawn(move || {
                let code = match receive(config, Some(net_shared)) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("watch: error: {e:#}");
                        1
                    }
                };
                std::process::exit(code);
            });
            cx.new(|_| Viewer { shared, shown: 0, current: None })
        })
        .detach_and_log_err(cx);
    });
    Ok(())
}

/// Turns received pixel buffers into Metal textures exactly as GPUI's surface element does
/// (gpui_platform_apple's metal_renderer.rs: plane 0 as R8Unorm, plane 1 as RG8Unorm through
/// a CVMetalTextureCache). Checks the decoder's buffers are drawable without a window, which
/// matters because GPUI doesn't draw while the screen is locked.
struct MetalCheck {
    cache: CFRetained<objc2_core_video::CVMetalTextureCache>,
    ok: u64,
    failed: u64,
    micros: u64,
}

impl MetalCheck {
    fn new() -> Option<Self> {
        let device = objc2_metal::MTLCreateSystemDefaultDevice()?;
        let mut cache = std::ptr::null_mut();
        // SAFETY: a valid device and a writable out pointer.
        let status = unsafe {
            objc2_core_video::CVMetalTextureCache::create(None, None, &device, None, std::ptr::NonNull::from(&mut cache))
        };
        if status != 0 || cache.is_null() {
            return None;
        }
        // SAFETY: the create call returned +1 on this non-null cache.
        let cache = unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(cache)) };
        Some(Self { cache, ok: 0, failed: 0, micros: 0 })
    }

    fn check(&mut self, pb: &CVPixelBuffer) {
        use objc2_metal::MTLPixelFormat;
        let t0 = Instant::now();
        let mut all = CVPixelBufferGetPixelFormatType(pb) == u32::from_be_bytes(*b"420f");
        for (plane, format) in [(0, MTLPixelFormat::R8Unorm), (1, MTLPixelFormat::RG8Unorm)] {
            let mut texture = std::ptr::null_mut();
            // SAFETY: as GPUI does: a two-plane buffer, its plane sizes, a writable out pointer.
            let status = unsafe {
                objc2_core_video::CVMetalTextureCache::create_texture_from_image(
                    None,
                    &self.cache,
                    pb,
                    None,
                    format,
                    CVPixelBufferGetWidthOfPlane(pb, plane),
                    CVPixelBufferGetHeightOfPlane(pb, plane),
                    plane,
                    std::ptr::NonNull::from(&mut texture),
                )
            };
            if status != 0 || texture.is_null() {
                all = false;
            } else {
                // SAFETY: +1 from the create call; dropping releases it.
                let texture = unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(texture)) };
                all &= objc2_core_video::CVMetalTextureGetTexture(&texture).is_some();
            }
        }
        self.micros += t0.elapsed().as_micros() as u64;
        if all { self.ok += 1 } else { self.failed += 1 }
    }
}

#[derive(Default)]
struct Tally {
    arrive_delays: Vec<f64>,
    codes: BTreeSet<u64>,
    frames: u64,
    unreadable: u64,
    first_arrival: Option<Instant>,
    last_arrival: Option<Instant>,
    max_gap_ms: f64,
    stalls: u64,
    buffer_kind: String,
    pixel_format: String,
    resolution: String,
    saved: u32,
    metal: Option<MetalCheck>,
}

fn receive(config: Config, window: Option<Arc<Mutex<Shared>>>) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async move {
        let token = spike::token("watcher", spike::ROOM, false);
        let (room, mut events) =
            Room::connect(&config.url, &token, RoomOptions::default()).await.context("connecting to LiveKit")?;
        eprintln!("watch: connected, waiting for a share");
        let track = loop {
            match events.recv().await.context("room closed")? {
                RoomEvent::TrackSubscribed { track: RemoteTrack::Video(track), .. } => break track,
                _ => continue,
            }
        };
        eprintln!("watch: subscribed to {}", track.sid());
        let mut stream = NativeVideoStream::new(track.rtc_track());
        let mut tally = Tally { metal: if config.metal_check { MetalCheck::new() } else { None }, ..Default::default() };
        let interval_ms = 1000.0 / f64::from(config.fps);
        let deadline = tokio::time::sleep(Duration::from_secs(config.seconds + 3600));
        tokio::pin!(deadline);
        let mut last_print = Instant::now();
        let mut frames_at_print = 0;
        loop {
            let frame = tokio::select! {
                frame = stream.next() => match frame { Some(f) => f, None => break },
                _ = &mut deadline => break,
            };
            let now_ms = spike::now_ms();
            let now = Instant::now();
            if tally.first_arrival.is_none() {
                tally.first_arrival = Some(now);
                deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(config.seconds));
            }
            if let Some(prev) = tally.last_arrival {
                let gap = now.duration_since(prev).as_secs_f64() * 1000.0;
                tally.max_gap_ms = tally.max_gap_ms.max(gap);
                if gap > 2.0 * interval_ms {
                    tally.stalls += 1;
                }
            }
            tally.last_arrival = Some(now);
            tally.frames += 1;

            let (code, picture) = read_frame(&frame.buffer, &mut tally, now_ms, window.is_some(), &config, &window);
            match code {
                Some(ts) => {
                    tally.arrive_delays.push(now_ms as f64 - ts as f64);
                    tally.codes.insert(ts);
                    if let Some(dir) = &config.save_frames
                        && tally.saved < 3
                        && tally.frames % 150 == 0
                    {
                        save_frame(&frame.buffer, dir, tally.saved)?;
                        tally.saved += 1;
                    }
                }
                None => tally.unreadable += 1,
            }
            if let (Some(shared), Some(picture)) = (&window, picture) {
                let mut shared = shared.lock().expect("lock");
                shared.seq += 1;
                let seq = shared.seq;
                shared.latest = Some((seq, code, picture));
            }
            if last_print.elapsed() >= Duration::from_secs(1) {
                let mut recent: Vec<f64> = tally.arrive_delays.iter().rev().take(60).copied().collect();
                eprintln!(
                    "watch: {} fps, delay p50 {:.0} ms ({})",
                    tally.frames - frames_at_print,
                    spike::percentile(&mut recent, 50.0).unwrap_or(f64::NAN),
                    tally.resolution
                );
                frames_at_print = tally.frames;
                last_print = Instant::now();
            }
        }

        let span = match (tally.first_arrival, tally.last_arrival) {
            (Some(a), Some(b)) => b.duration_since(a).as_secs_f64(),
            _ => 0.0,
        };
        let (first, last) = (tally.codes.first().copied(), tally.codes.last().copied());
        let expected = match (first, last) {
            (Some(a), Some(b)) => ((b - a) as f64 / interval_ms).round() as u64 + 1,
            _ => 0,
        };
        let unique = tally.codes.len() as u64;
        let mut summary = serde_json::json!({
            "fps_target": config.fps,
            "draw": if window.is_some() { config.draw.clone() } else { "headless".into() },
            "frames_received": tally.frames,
            "received_fps": if span > 0.0 { (tally.frames.saturating_sub(1)) as f64 / span } else { 0.0 },
            "unique_frames": unique,
            "unreadable_frames": tally.unreadable,
            "expected_frames_at_target": expected,
            "missing_vs_target": expected.saturating_sub(unique),
            "stalls_over_2_intervals": tally.stalls,
            "max_gap_ms": tally.max_gap_ms,
            "buffer": tally.buffer_kind,
            "pixel_format": tally.pixel_format,
            "resolution": tally.resolution,
            "arrive_delay_ms": delays(&mut tally.arrive_delays),
        });
        if let Some(metal) = &tally.metal {
            summary["metal_textures_like_gpui"] = serde_json::json!({
                "ok": metal.ok,
                "failed": metal.failed,
                "ms_per_frame": metal.micros as f64 / (metal.ok + metal.failed).max(1) as f64 / 1000.0,
            });
        }
        if let Some(shared) = &window {
            let mut shared = shared.lock().expect("lock");
            summary["display_delay_ms"] = delays(&mut shared.display_delays);
            summary["frames_drawn"] = shared.drawn.into();
            if shared.converted > 0 {
                summary["convert_to_bgra_ms_per_frame"] =
                    (shared.convert_us as f64 / shared.converted as f64 / 1000.0).into();
            }
        }
        for stat in track.get_stats().await.unwrap_or_default() {
            if let RtcStats::InboundRtp(i) = stat {
                let inb = &i.inbound;
                if inb.frames_decoded == 0 {
                    continue;
                }
                summary["decoder"] = inb.decoder_implementation.clone().into();
                summary["power_efficient_decoder"] = inb.power_efficient_decoder.into();
                summary["frames_decoded"] = inb.frames_decoded.into();
                summary["frames_dropped"] = inb.frames_dropped.into();
                summary["decode_ms_per_frame"] =
                    (inb.total_decode_time * 1000.0 / f64::from(inb.frames_decoded)).into();
                summary["freeze_count"] = inb.freeze_count.into();
                summary["total_freeze_s"] = inb.total_freeze_duration.into();
                summary["jitter_buffer_ms_avg"] = (inb.jitter_buffer_delay * 1000.0
                    / inb.jitter_buffer_emitted_count.max(1) as f64)
                    .into();
                summary["nack"] = inb.nack_count.into();
                summary["pli"] = inb.pli_count.into();
                summary["packets_lost"] = i.received.packets_lost.into();
            }
        }
        let text = serde_json::to_string_pretty(&summary)?;
        println!("{text}");
        if let Some(out) = &config.out {
            std::fs::write(out, &text)?;
        }
        room.close().await.ok();
        Ok(())
    })
}

fn delays(values: &mut [f64]) -> serde_json::Value {
    let n = values.len();
    let mean = if n > 0 { values.iter().sum::<f64>() / n as f64 } else { f64::NAN };
    serde_json::json!({
        "n": n,
        "mean": mean,
        "p50": spike::percentile(values, 50.0),
        "p95": spike::percentile(values, 95.0),
        "p99": spike::percentile(values, 99.0),
        "max": values.last(),
    })
}

/// Read the time code, and make the picture the window will draw (if any).
fn read_frame(
    buffer: &BoxVideoBuffer,
    tally: &mut Tally,
    now_ms: u64,
    for_window: bool,
    config: &Config,
    window: &Option<Arc<Mutex<Shared>>>,
) -> (Option<u64>, Option<Picture>) {
    let (w, h) = (buffer.width(), buffer.height());
    tally.resolution = format!("{w}x{h}");
    let native = buffer.as_native().map(|n| n.get_cv_pixel_buffer()).filter(|p| !p.is_null());
    let code;
    let mut picture = None;
    if let Some(ptr) = native {
        // SAFETY: a live CVPixelBuffer owned by this frame; retain it for as long as we keep it.
        let pb: CFRetained<CVPixelBuffer> =
            unsafe { CFRetained::retain(std::ptr::NonNull::new_unchecked(ptr.cast())) };
        let format = CVPixelBufferGetPixelFormatType(&pb);
        if tally.buffer_kind.is_empty() {
            #[link(name = "CoreVideo", kind = "framework")]
            unsafe extern "C" {
                fn CVPixelBufferGetIOSurface(pb: &CVPixelBuffer) -> *const std::ffi::c_void;
            }
            // GPUI's surface element turns the buffer into Metal textures, which needs IOSurface backing.
            // SAFETY: a valid pixel buffer; the result is only compared with null.
            let iosurface = unsafe { !CVPixelBufferGetIOSurface(&pb).is_null() };
            tally.buffer_kind = format!("native CVPixelBuffer (IOSurface-backed: {iosurface})");
            tally.pixel_format = String::from_utf8_lossy(&format.to_be_bytes()).into_owned();
        }
        code = luma_of_pixel_buffer(&pb).and_then(|cells| spike::decode(&cells, now_ms));
        if let Some(metal) = &mut tally.metal {
            metal.check(&pb);
        }
        if for_window && config.draw == "surface" {
            picture = Some(Picture::Surface(pb));
        }
    } else {
        if tally.buffer_kind.is_empty() {
            tally.buffer_kind = format!("{:?}", buffer.buffer_type());
        }
        let i420 = buffer.to_i420();
        let (y, _, _) = i420.data();
        let (sy, _, _) = i420.strides();
        code = spike::decode(&spike::read_luma(y, sy as usize, w as usize, h as usize), now_ms);
    }
    if for_window && picture.is_none() {
        // The image path: convert whatever arrived to BGRA on the CPU, as Windows and
        // Linux would have to (GPUI's surface element is macOS only).
        let t0 = Instant::now();
        let mut data = vec![0u8; (w * h * 4) as usize];
        buffer.to_argb(VideoFormatType::ARGB, &mut data, w * 4, w as i32, h as i32);
        if let Some(shared) = window {
            let mut shared = shared.lock().expect("lock");
            shared.convert_us += t0.elapsed().as_micros() as u64;
            shared.converted += 1;
        }
        picture = Some(Picture::Bgra { data, width: w, height: h });
    }
    (code, picture)
}

fn luma_of_pixel_buffer(pb: &CVPixelBuffer) -> Option<[bool; spike::CELLS]> {
    // SAFETY: lock for reading, read plane 0 within its reported bounds, unlock.
    unsafe {
        if CVPixelBufferLockBaseAddress(pb, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let base = CVPixelBufferGetBaseAddressOfPlane(pb, 0).cast::<u8>();
        let stride = CVPixelBufferGetBytesPerRowOfPlane(pb, 0);
        let (w, h) = (CVPixelBufferGetWidthOfPlane(pb, 0), CVPixelBufferGetHeightOfPlane(pb, 0));
        let cells = (!base.is_null()).then(|| {
            let plane = std::slice::from_raw_parts(base, stride * h);
            spike::read_luma(plane, stride, w, h)
        });
        CVPixelBufferUnlockBaseAddress(pb, CVPixelBufferLockFlags::ReadOnly);
        cells
    }
}

/// A frame of our own test window, for the report (only frames whose time code read back).
fn save_frame(buffer: &BoxVideoBuffer, dir: &str, n: u32) -> Result<()> {
    let (w, h) = (buffer.width(), buffer.height());
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    // libyuv's ABGR is R,G,B,A in memory.
    buffer.to_argb(VideoFormatType::ABGR, &mut rgba, w * 4, w as i32, h as i32);
    let image = image::RgbaImage::from_raw(w, h, rgba).context("frame size")?;
    std::fs::create_dir_all(dir)?;
    let path = format!("{dir}/received-{n}.png");
    image.save(&path)?;
    eprintln!("watch: saved {path}");
    Ok(())
}
