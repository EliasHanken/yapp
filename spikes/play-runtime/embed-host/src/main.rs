//! A stand-in for the YAPP app in slice 0's measurements: a GPUI window that lays out and
//! paints a list of text rows every frame (about what scrolling a channel costs), and
//! times its own frames while the game runs next to it or inside it.
//!
//! ```text
//! embed-host --mode alone                       the window by itself: the baseline
//! embed-host --mode popout --play BIN           the game in its own window beside it
//! embed-host --mode shm    --play BIN           the game's frames through shared memory
//! embed-host --mode pipe   --play BIN           the game's frames through a pipe
//! embed-host --mode drawlist --play BIN [--draw quads|images]
//!                                               the game's draw list through a pipe,
//!                                               painted here by GPUI itself
//!            [--seconds 12] [--sprites 2000] [--in-front]
//! ```
//!
//! In `shm` and `pipe` the game renders off screen at 1280 x 720 and each frame becomes a
//! GPUI image, the way the app draws a screen share off macOS
//! (`apps/desktop-gpui/src/share_video.rs`). In `drawlist` the game has no GPU and no
//! window at all: it sends what to draw, and this window paints it.

use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    App, BorderStyle, Bounds, Context, Corners, ObjectFit, RenderImage, Window, WindowBounds,
    WindowKind, WindowOptions, canvas, div, img, point, prelude::*, px, quad, rgb, rgba, size,
    transparent_black,
};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
/// The frame file's header (see `host/src/window.rs`).
const HEADER: usize = 64;
const FRAME_BYTES: usize = (WIDTH * HEIGHT * 4) as usize;
/// Frames before this are not counted: windows opening, shaders compiling.
const WARM_UP: Duration = Duration::from_secs(2);

/// A frame as it arrived: its sequence number, when the game produced it, its pixels.
struct Arrived {
    sequence: u64,
    produced_ns: u64,
    pixels: Vec<u8>,
}

/// One sprite of a draw list (see `host/src/drawlist.rs`).
#[derive(Clone, Copy)]
struct Sprite {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    colour: u32,
}

/// A draw list as it arrived.
struct DrawList {
    sequence: u64,
    produced_ns: u64,
    sprites: Vec<Sprite>,
}

/// Read draw lists from the game's stdout for as long as it writes them, keeping the
/// newest.
fn read_draw_lists(
    mut out: impl std::io::Read + Send + 'static,
    latest: Arc<Mutex<Option<DrawList>>>,
) {
    std::thread::spawn(move || {
        let mut header = [0u8; 24];
        let mut body = Vec::new();
        loop {
            if out.read_exact(&mut header).is_err() {
                return;
            }
            let word =
                |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().expect("8 bytes"));
            let count = u32::from_le_bytes(header[16..20].try_into().expect("4 bytes")) as usize;
            // What the plan's draw-list cap would refuse; here only a sanity bound.
            if count > 100_000 {
                return;
            }
            body.resize(count * 20, 0);
            if out.read_exact(&mut body).is_err() {
                return;
            }
            let f = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            let sprites = body
                .as_chunks::<20>()
                .0
                .iter()
                .map(|s| Sprite {
                    x: f(&s[0..4]),
                    y: f(&s[4..8]),
                    w: f(&s[8..12]),
                    h: f(&s[12..16]),
                    colour: u32::from_le_bytes([s[16], s[17], s[18], s[19]]),
                })
                .collect();
            if let Ok(mut latest) = latest.lock() {
                *latest = Some(DrawList {
                    sequence: word(0),
                    produced_ns: word(8),
                    sprites,
                });
            }
        }
    });
}

enum Source {
    None,
    Shared {
        path: std::path::PathBuf,
        map: Option<memmap2::Mmap>,
        seen: u64,
    },
    Pipe(Arc<Mutex<Option<Arrived>>>),
}

impl Source {
    /// The newest frame, if one came since the last call; the second value is how long
    /// copying it out took, in milliseconds.
    fn take(&mut self) -> Option<(Arrived, f64)> {
        match self {
            Source::None => None,
            Source::Shared { path, map, seen } => {
                if map.is_none() {
                    let file = std::fs::File::open(&*path).ok()?;
                    if file.metadata().ok()?.len() < (HEADER + FRAME_BYTES) as u64 {
                        return None;
                    }
                    // SAFETY: the file is this spike's own, written only by the game this
                    // process started. A frame being written while we copy is detected by
                    // its sequence number below and skipped.
                    *map = Some(unsafe { memmap2::Mmap::map(&file) }.ok()?);
                }
                let bytes = map.as_ref()?;
                // The writer's sequence lock (`host/src/window.rs`): the same number, and
                // an even one, before and after the copy means the copy is whole.
                // SAFETY: the mapping starts on a page boundary and is longer than eight
                // bytes; the writer stores this word atomically.
                let lock = unsafe { &*bytes.as_ptr().cast::<AtomicU64>() };
                let sequence = lock.load(Ordering::Acquire);
                if sequence == *seen || sequence % 2 == 1 {
                    return None;
                }
                let begun = Instant::now();
                let produced_ns = u64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes"));
                let pixels = bytes[HEADER..HEADER + FRAME_BYTES].to_vec();
                if lock.load(Ordering::Acquire) != sequence {
                    return None;
                }
                *seen = sequence;
                Some((
                    Arrived {
                        sequence,
                        produced_ns,
                        pixels,
                    },
                    begun.elapsed().as_secs_f64() * 1000.0,
                ))
            }
            // The reader thread already copied it out of the pipe.
            Source::Pipe(latest) => latest.lock().ok()?.take().map(|frame| (frame, 0.0)),
        }
    }
}

/// Read frames from the game's stdout for as long as it writes them, keeping the newest.
fn read_pipe(
    mut out: impl std::io::Read + Send + 'static,
    latest: Arc<Mutex<Option<Arrived>>>,
    read_ms: Arc<Mutex<Vec<f64>>>,
) {
    std::thread::spawn(move || {
        let mut header = [0u8; HEADER];
        loop {
            if out.read_exact(&mut header).is_err() {
                return;
            }
            let begun = Instant::now();
            let mut pixels = vec![0u8; FRAME_BYTES];
            if out.read_exact(&mut pixels).is_err() {
                return;
            }
            let word =
                |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().expect("8 bytes"));
            if let Ok(mut times) = read_ms.lock() {
                times.push(begun.elapsed().as_secs_f64() * 1000.0);
            }
            if let Ok(mut latest) = latest.lock() {
                *latest = Some(Arrived {
                    sequence: word(0),
                    produced_ns: word(8),
                    pixels,
                });
            }
        }
    });
}

struct Host {
    /// Draw lists from the game, when the mode is `drawlist`.
    lists: Option<Arc<Mutex<Option<DrawList>>>>,
    /// The newest draw list, painted every frame until the next one comes.
    sprites: Arc<Vec<Sprite>>,
    /// Paint each sprite as an image (one shared picture) instead of a rounded quad.
    sprite_image: Option<Arc<RenderImage>>,
    mode: String,
    seconds: f64,
    source: Source,
    child: Option<Child>,
    picture: Option<Arc<RenderImage>>,
    opened: Instant,
    last_render: Option<Instant>,
    frame: u64,
    intervals_ms: Vec<f64>,
    /// From the game producing a frame to this window picking it up to draw.
    latency_ms: Vec<f64>,
    copy_ms: Vec<f64>,
    pipe_read_ms: Arc<Mutex<Vec<f64>>>,
    shown: u64,
    /// Frames the game produced that were never shown (a newer one replaced them).
    missed: u64,
    last_sequence: u64,
    done: bool,
}

impl Host {
    fn finish(&mut self, cx: &mut Context<Self>) {
        if self.done {
            return;
        }
        self.done = true;
        if let Some(mut child) = self.child.take() {
            // The pop-out prints its own results when its time is up; give it a moment.
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Source::Shared { path, map, .. } = &mut self.source {
            *map = None;
            let _ = std::fs::remove_file(&*path);
        }
        let pipe_read = self
            .pipe_read_ms
            .lock()
            .map(|t| t.clone())
            .unwrap_or_default();
        let counted = self.seconds - WARM_UP.as_secs_f64();
        println!(
            "{{\"kind\":\"app-stand-in\",\"mode\":\"{}\",\"frames\":{},\"frames_per_second\":{:.2},{},\"game_frames_shown\":{},\"game_frames_missed\":{},{},{},{}}}",
            self.mode,
            self.intervals_ms.len(),
            self.intervals_ms.len() as f64 / counted,
            stats("interval_ms", &self.intervals_ms),
            self.shown,
            self.missed,
            stats("latency_ms", &self.latency_ms),
            stats("copy_ms", &self.copy_ms),
            stats("pipe_read_ms", &pipe_read),
        );
        cx.quit();
        // The results are out: don't depend on how each platform winds its loop down.
        let _ = std::io::Write::flush(&mut std::io::stdout());
        std::process::exit(0);
    }
}

/// `"prefix_p50":..` and the rest, nearest rank.
fn stats(prefix: &str, samples: &[f64]) -> String {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = |p: f64| {
        if sorted.is_empty() {
            return 0.0;
        }
        sorted[((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len()) - 1]
    };
    let mean = if sorted.is_empty() {
        0.0
    } else {
        sorted.iter().sum::<f64>() / sorted.len() as f64
    };
    format!(
        "\"{prefix}_n\":{},\"{prefix}_p50\":{:.4},\"{prefix}_p95\":{:.4},\"{prefix}_p99\":{:.4},\"{prefix}_max\":{:.4},\"{prefix}_mean\":{:.4}",
        sorted.len(),
        rank(0.50),
        rank(0.95),
        rank(0.99),
        sorted.last().copied().unwrap_or(0.0),
        mean
    )
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.request_animation_frame();
        let now = Instant::now();
        let elapsed = now.duration_since(self.opened);
        let counting = elapsed >= WARM_UP;
        if let Some(last) = self.last_render.replace(now)
            && counting
        {
            self.intervals_ms
                .push(now.duration_since(last).as_secs_f64() * 1000.0);
        }
        if self.frame == 0 {
            eprintln!("embed-host: first frame drawn ({})", self.mode);
        }
        self.frame += 1;

        if let Some((arrived, copy_ms)) = self.source.take() {
            if counting {
                self.latency_ms
                    .push(now_ns().saturating_sub(arrived.produced_ns) as f64 / 1e6);
                self.copy_ms.push(copy_ms);
                self.shown += 1;
                // The game counts in twos (odd means "being written").
                self.missed +=
                    (arrived.sequence.saturating_sub(self.last_sequence) / 2).saturating_sub(1);
            }
            self.last_sequence = arrived.sequence;
            // The game's BGRA bytes become the image as they are, like a screen share's.
            if let Some(buffer) = image::RgbaImage::from_raw(WIDTH, HEIGHT, arrived.pixels) {
                let next = Arc::new(RenderImage::new([image::Frame::new(buffer)]));
                // Images stay in GPUI's atlas until dropped: without this, memory grows.
                if let Some(old) = self.picture.replace(next) {
                    let _ = window.drop_image(old);
                }
            }
        }
        if let Some(list) = self
            .lists
            .as_ref()
            .and_then(|lists| lists.lock().ok()?.take())
        {
            if counting {
                self.latency_ms
                    .push(now_ns().saturating_sub(list.produced_ns) as f64 / 1e6);
                self.shown += 1;
                self.missed +=
                    (list.sequence.saturating_sub(self.last_sequence) / 2).saturating_sub(1);
            }
            self.last_sequence = list.sequence;
            self.sprites = Arc::new(list.sprites);
        }
        if elapsed.as_secs_f64() >= self.seconds {
            self.finish(cx);
        }

        // Forty rows that move and change every frame, so GPUI lays out and paints text
        // each time, as it does while a channel scrolls.
        let offset = (elapsed.as_secs_f32() * 120.0) % 28.0;
        let first = (elapsed.as_secs_f32() * 120.0 / 28.0) as u64;
        let rows = (0..40u64).map(|row| {
            let n = first + row;
            div()
                .h(px(28.0))
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(72.0))
                        .text_color(rgb(0x8a93a6))
                        .child(format!("user {}", n % 17)),
                )
                .child(format!(
                    "message {n}: the quick brown fox jumps over the lazy dog (frame {})",
                    self.frame
                ))
        });
        let list = div()
            .w(px(520.0))
            .h_full()
            .overflow_hidden()
            .relative()
            .child(
                div()
                    .absolute()
                    .top(px(-offset))
                    .left_0()
                    .w_full()
                    .children(rows),
            );
        let stage = match &self.picture {
            Some(picture) => div().flex_1().h_full().child(
                img(picture.clone())
                    .object_fit(ObjectFit::Contain)
                    .size_full(),
            ),
            None if self.lists.is_some() => {
                let (sprites, image) = (self.sprites.clone(), self.sprite_image.clone());
                div().flex_1().h_full().child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            paint_sprites(bounds, &sprites, image.as_ref(), window)
                        },
                    )
                    .size_full(),
                )
            }
            None => div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .child(format!("mode: {}", self.mode)),
        };
        div()
            .size_full()
            .flex()
            .bg(rgb(0x16181d))
            .text_color(rgb(0xd8dce6))
            .text_sm()
            .child(list)
            .child(stage)
    }
}

/// Paint a draw list into `bounds`, the game's 1280 x 720 stage scaled to fit.
fn paint_sprites(
    bounds: Bounds<gpui::Pixels>,
    sprites: &[Sprite],
    image: Option<&Arc<RenderImage>>,
    window: &mut Window,
) {
    let scale = (f32::from(bounds.size.width) / WIDTH as f32)
        .min(f32::from(bounds.size.height) / HEIGHT as f32);
    window.paint_quad(gpui::fill(bounds, rgb(0x0d0f14)));
    for sprite in sprites {
        let at = Bounds::new(
            point(
                bounds.origin.x + px(sprite.x * scale),
                bounds.origin.y + px(sprite.y * scale),
            ),
            size(px(sprite.w * scale), px(sprite.h * scale)),
        );
        match image {
            Some(image) => {
                let _ = window.paint_image(at, at, Corners::default(), image.clone(), 0, false);
            }
            None => {
                // The game's colour is R, G, B, A in memory order.
                let c = sprite.colour;
                let colour =
                    rgba((c & 0xff) << 24 | (c >> 8 & 0xff) << 16 | (c >> 16 & 0xff) << 8 | 0xff);
                let radius = px(sprite.w * scale / 2.0);
                window.paint_quad(quad(
                    at,
                    radius,
                    colour,
                    px(0.0),
                    transparent_black(),
                    BorderStyle::default(),
                ));
            }
        }
    }
}

/// A 32 x 32 disc with a soft edge, like the pop-out's sprite texture.
fn disc() -> Arc<RenderImage> {
    let image = image::RgbaImage::from_fn(32, 32, |x, y| {
        let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
        let alpha = ((15.5 - (dx * dx + dy * dy).sqrt()) / 1.5).clamp(0.0, 1.0);
        // GPUI's images are BGRA with premultiplied alpha.
        let v = (alpha * 255.0) as u8;
        image::Rgba([v / 2, (v as f32 * 0.8) as u8, v, v])
    });
    Arc::new(RenderImage::new([image::Frame::new(image)]))
}

/// Keep this process's windows below every other app's, for a try-out while someone is
/// using the screen. GPUI has no window level for it, so on macOS this asks AppKit.
#[cfg(target_os = "macos")]
mod behind {
    use std::ffi::{CStr, c_void};

    type Id = *mut c_void;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const std::ffi::c_char) -> Id;
        fn sel_registerName(name: *const std::ffi::c_char) -> Id;
        fn objc_msgSend();
    }

    /// Call on the main thread, once the window exists.
    pub fn send() {
        // `objc_msgSend` takes the signature of the method it reaches.
        let raw = objc_msgSend as unsafe extern "C" fn();
        // SAFETY: each cast gives `objc_msgSend` the C signature of the AppKit method
        // named beside it, and the receivers are live objects AppKit just returned.
        unsafe {
            let object: unsafe extern "C" fn(Id, Id) -> Id = std::mem::transmute(raw);
            let count: unsafe extern "C" fn(Id, Id) -> usize = std::mem::transmute(raw);
            let at: unsafe extern "C" fn(Id, Id, usize) -> Id = std::mem::transmute(raw);
            let set_level: unsafe extern "C" fn(Id, Id, isize) = std::mem::transmute(raw);
            let selector = |name: &CStr| sel_registerName(name.as_ptr());

            let app = object(
                objc_getClass(c"NSApplication".as_ptr()),
                selector(c"sharedApplication"),
            );
            let windows = object(app, selector(c"windows"));
            for index in 0..count(windows, selector(c"count")) {
                let window = at(windows, selector(c"objectAtIndex:"), index);
                // One below normal windows, as winit's `AlwaysOnBottom`.
                set_level(window, selector(c"setLevel:"), -1);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod behind {
    pub fn send() {}
}

fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
    }
    None
}

fn main() {
    let mode = arg("--mode").unwrap_or_else(|| "alone".into());
    let seconds: f64 = arg("--seconds")
        .and_then(|s| s.parse().ok())
        .unwrap_or(12.0);
    let sprites = arg("--sprites").unwrap_or_else(|| "2000".into());
    let play = arg("--play");
    let pulley = std::env::args().any(|a| a == "--pulley");
    // Float above other windows (still without the keyboard), for a run that counts:
    // macOS doesn't draw a covered window.
    let in_front = std::env::args().any(|a| a == "--in-front");
    // The run is timed by the frames this window draws. A window that is never drawn
    // (covered on macOS, or no screen at all) would wait for ever: say so and stop.
    {
        let mode = mode.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs_f64(seconds + 20.0));
            println!(
                "{{\"kind\":\"failed\",\"command\":\"embed-host --mode {mode}\",\"reason\":\"its window was not drawn for the length of the run\"}}"
            );
            std::process::exit(3);
        });
    }
    // The game runs a little longer than this window measures, so it is there throughout.
    let game_seconds = format!("{}", seconds + 1.0);

    let pipe_read_ms = Arc::new(Mutex::new(Vec::new()));
    let mut source = Source::None;
    let mut lists = None;
    let draw_images = arg("--draw").as_deref() == Some("images");
    let mut child = None;
    if mode != "alone" {
        let play =
            play.expect("--play BIN: the yapp-play-spike binary built with the `window` feature");
        let mut args: Vec<std::ffi::OsString> = match mode.as_str() {
            "popout" => vec!["window".into()],
            "shm" => {
                let path = std::env::temp_dir()
                    .join(format!("yapp-play-spike-{}.frame", std::process::id()));
                let _ = std::fs::remove_file(&path);
                let args = vec!["offscreen".into(), "--shm".into(), path.clone().into()];
                source = Source::Shared {
                    path,
                    map: None,
                    seen: 0,
                };
                args
            }
            "pipe" => vec!["offscreen".into(), "--pipe".into()],
            "drawlist" => vec!["drawlist".into()],
            other => panic!("unknown --mode {other}"),
        };
        args.extend([
            "--seconds".into(),
            game_seconds.into(),
            "--sprites".into(),
            sprites.into(),
        ]);
        if pulley {
            args.push("--pulley".into());
        }
        if in_front {
            args.push("--in-front".into());
        }
        let mut command = Command::new(play);
        command
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::inherit());
        if mode == "pipe" || mode == "drawlist" {
            command.stdout(Stdio::piped());
        }
        let mut spawned = command.spawn().expect("start the game");
        if mode == "pipe" {
            let latest = Arc::new(Mutex::new(None));
            read_pipe(
                spawned.stdout.take().expect("piped stdout"),
                latest.clone(),
                pipe_read_ms.clone(),
            );
            source = Source::Pipe(latest);
        }
        if mode == "drawlist" {
            let latest = Arc::new(Mutex::new(None));
            read_draw_lists(spawned.stdout.take().expect("piped stdout"), latest.clone());
            lists = Some(latest);
        }
        child = Some(spawned);
    }

    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1180.0), px(420.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            // A measurement: never take the keyboard, and float only when asked.
            focus: false,
            kind: if in_front {
                WindowKind::PopUp
            } else {
                WindowKind::Normal
            },
            // Draw every frame though the window isn't focused (the default is 30 fps).
            inactive_frame_interval: None,
            low_power_frame_interval: None,
            ..Default::default()
        };
        let host = Host {
            lists,
            sprites: Arc::new(Vec::new()),
            sprite_image: draw_images.then(disc),
            mode: if mode == "drawlist" {
                format!("drawlist, {}", if draw_images { "images" } else { "quads" })
            } else {
                mode.clone()
            },
            seconds,
            source,
            child,
            picture: None,
            opened: Instant::now(),
            last_render: None,
            frame: 0,
            intervals_ms: Vec::new(),
            latency_ms: Vec::new(),
            copy_ms: Vec::new(),
            pipe_read_ms: pipe_read_ms.clone(),
            shown: 0,
            missed: 0,
            last_sequence: 0,
            done: false,
        };
        let mut host = Some(host);
        cx.open_window(options, move |_window, cx| {
            eprintln!("embed-host: window opened");
            if !in_front {
                behind::send();
            }
            cx.new(|_| host.take().expect("opened once"))
        })
        .detach_and_log_err(cx);
    });
}
