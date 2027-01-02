//! Screens and a window that are drawn, for walking the app without sharing anything
//! real: nothing on screen is listed or read, and no permission is needed.
//!
//! Each is a test card ([`Card`]) with its own number, size and rate. What stays the same
//! shows how the picture came through: an edge one pixel wide (is it cut off?), a circle
//! (is it stretched?), a line every 100 pixels, stripes 1, 2, 4 and 8 pixels wide (is it
//! sharp?) and colours. What moves shows that it runs: the time since the share began, the
//! number of the frame, and a bar that crosses once a second. Drawn at its own size and
//! then scaled down to what is sent, as a real capture is. Each has a quiet tone of its own
//! for its sound, played nowhere here: once the person turns it on, whoever opens the share
//! gets it. Two programs have a tone too, to share without a picture.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::{I420Buffer, VideoBuffer as _};
use yapp_client_core::call::{
    OnlySoundSupport, ProgramSound, SharePicking, ShareSource, ShareSupport, ShareTarget, SoundOf,
};

use super::pattern::{StopOnDrop, at_pace};
use super::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, ShareSound, SoundOut,
    SoundSource, fit_within,
};
use crate::headless::{Headless, SAMPLES_PER_FRAME};

/// The drawn screens and window. None of them is this machine's.
#[derive(Debug, Clone, Default)]
pub struct TestScreens {
    fails: Option<CaptureError>,
}

/// One of them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drawn {
    target: ShareTarget,
    name: &'static str,
    size: FrameSize,
    fps: u32,
    /// Its tone.
    hz: f64,
}

/// A screen larger than what is sent, one that stands upright, and a small window.
const ALL: [Drawn; 3] = [
    Drawn {
        target: ShareTarget::Screen(1),
        name: "Test display 1",
        size: FrameSize {
            width: 2560,
            height: 1440,
        },
        fps: 60,
        hz: 330.0,
    },
    Drawn {
        target: ShareTarget::Screen(2),
        name: "Test display 2, upright",
        size: FrameSize {
            width: 1080,
            height: 1920,
        },
        fps: 30,
        hz: 440.0,
    },
    Drawn {
        target: ShareTarget::Window(3),
        name: "Test window",
        size: FrameSize {
            width: 960,
            height: 640,
        },
        fps: 30,
        hz: 550.0,
    },
];

/// The programs whose sound can be shared alone, by number, and the tone each plays.
const PROGRAMS: [(u64, &str, f64); 2] = [(1, "Test player", 660.0), (2, "Test browser", 880.0)];

impl TestScreens {
    /// Every share of one fails with `error`.
    pub fn failing(error: CaptureError) -> Self {
        TestScreens { fails: Some(error) }
    }
}

impl ScreenSource for TestScreens {
    /// Picked from the app's own list on every system: the system's picker would offer
    /// what is really there.
    fn support(&self) -> ShareSupport {
        ShareSupport {
            picking: SharePicking::List,
            system_audio: true,
            picker_closes: true,
            // As it would go, to walk the setting: nothing real is in the picture either way.
            leaves_app_out: true,
        }
    }

    fn sources(&self) -> Result<Vec<ShareSource>, CaptureError> {
        let offered = |drawn: &Drawn| ShareSource {
            target: drawn.target,
            title: drawn.name.into(),
        };
        Ok(ALL.iter().map(offered).collect())
    }

    fn open(
        &self,
        target: ShareTarget,
        hide_app: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        if let Some(error) = &self.fails {
            return Err(error.clone());
        }
        let drawn = ALL.iter().find(|drawn| drawn.target == target);
        Ok(Box::new(Opened {
            drawn: *drawn.ok_or(CaptureError::NotFound)?,
            hide_app,
        }))
    }

    fn programs_support(&self) -> OnlySoundSupport {
        OnlySoundSupport::Here
    }

    fn programs(&self) -> Result<Vec<ProgramSound>, CaptureError> {
        let offered = |(id, name, _)| ProgramSound::new(id, name);
        Ok(PROGRAMS.into_iter().map(offered).collect())
    }

    fn program_sound(&self, id: u64) -> Option<Arc<dyn SoundSource>> {
        let (.., hz) = PROGRAMS.into_iter().find(|(program, ..)| *program == id)?;
        Some(Arc::new(Tone { hz }))
    }
}

/// A steady tone, half as loud on the right.
pub(crate) struct Tone {
    pub(crate) hz: f64,
}

impl SoundSource for Tone {
    fn start(&self, out: SoundOut) -> Result<Capture, CaptureError> {
        let tone = Headless::tone(self.hz);
        let stop = Arc::new(AtomicBool::new(false));
        let until = stop.clone();
        std::thread::Builder::new()
            .name("yapp-test-sound".into())
            .spawn(move || {
                let mut frame = [0; SAMPLES_PER_FRAME];
                let mut say = |n| {
                    tone(n, &mut frame);
                    let quieter = frame.iter().map(|sample| sample / QUIETER);
                    out.sound(quieter.flat_map(|left| [left, left / 2]).collect());
                };
                (0..AHEAD).for_each(&mut say);
                // As a system gives it: what a busy machine holds up comes late, not never.
                let began = Instant::now();
                for n in 0u32.. {
                    if until.load(Ordering::SeqCst) {
                        return;
                    }
                    say(u64::from(n) + AHEAD);
                    let next = began + Duration::from_millis(10) * (n + 1);
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            })
            .map_err(|e| CaptureError::Failed(e.to_string()))?;
        Ok(Capture::new(StopOnDrop(stop)))
    }
}

/// Frames of a tone sent ahead, so that a busy machine doesn't break it up.
const AHEAD: u64 = 5;

/// One picked to share.
struct Opened {
    drawn: Drawn,
    hide_app: bool,
}

impl Opened {
    fn is_screen(&self) -> bool {
        matches!(self.drawn.target, ShareTarget::Screen(_))
    }
}

impl OpenSource for Opened {
    fn size(&self) -> FrameSize {
        self.drawn.size
    }

    /// It's drawn, not captured, and says what a real one would.
    fn shows_this_app(&self) -> bool {
        self.is_screen() && !self.hide_app
    }

    fn leaves_app_out(&self) -> bool {
        self.is_screen() && self.hide_app
    }

    fn sound(&self) -> Option<ShareSound> {
        Some(ShareSound {
            of: match self.drawn.target {
                ShareTarget::Window(_) => SoundOf::App(Some(self.drawn.name.into())),
                _ => SoundOf::Computer,
            },
            source: Arc::new(Tone { hz: self.drawn.hz }),
        })
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        let until = stop.clone();
        std::thread::Builder::new()
            .name("yapp-test-screen".into())
            .spawn(move || {
                let drawn = self.drawn;
                let card = Card::new(&drawn);
                let sent = fit_within(drawn.size, out.size());
                let began = Instant::now();
                let every = Duration::from_secs(1) / drawn.fps;
                at_pace(every, &until, |n| {
                    out.frame(card.frame(n, began.elapsed(), sent));
                });
            })
            .map_err(|e| CaptureError::Failed(format!("couldn't start drawing: {e}")))?;
        Ok(Capture::new(StopOnDrop(stop)))
    }
}

/// How much quieter their tones are than a headless call's: a twentieth of full scale.
const QUIETER: i16 = 5;

/// Brightness, and the two parts of the colour (128 is none).
type Colour = [u8; 3];

const BLACK: Colour = [16, 128, 128];
const GREY: Colour = [60, 128, 128];
const LINE: Colour = [90, 128, 128];
const WHITE: Colour = [235, 128, 128];
/// Yellow, cyan, green, magenta, red and blue.
const COLOURS: [Colour; 6] = [
    [162, 44, 142],
    [131, 156, 44],
    [112, 72, 58],
    [84, 184, 198],
    [65, 100, 212],
    [35, 212, 114],
];

/// A picture being drawn: full brightness, and colour for each two by two pixels. Its
/// sides are even.
#[derive(Clone)]
struct Canvas {
    width: usize,
    height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

impl Canvas {
    fn new(size: FrameSize, colour: Colour) -> Self {
        let (width, height) = (size.width as usize & !1, size.height as usize & !1);
        let [y, u, v] = colour;
        Canvas {
            width,
            height,
            y: vec![y; width * height],
            u: vec![u; width * height / 4],
            v: vec![v; width * height / 4],
        }
    }

    /// Fills the rectangle `w` × `h` at `x`, `y`, as far as it's in the picture.
    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, colour: Colour) {
        let (right, bottom) = ((x + w).min(self.width), (y + h).min(self.height));
        if x >= right || y >= bottom {
            return;
        }
        for row in y..bottom {
            self.y[row * self.width + x..row * self.width + right].fill(colour[0]);
        }
        let half = self.width / 2;
        for row in y / 2..bottom.div_ceil(2) {
            let across = row * half + x / 2..row * half + right.div_ceil(2);
            self.u[across.clone()].fill(colour[1]);
            self.v[across].fill(colour[2]);
        }
    }

    /// Writes `text` (digits, `:` and `.`) at `x`, `y`, `tall` pixels tall; returns how
    /// wide it came out.
    fn write(&mut self, text: &str, x: usize, y: usize, tall: usize, colour: Colour) -> usize {
        let thick = (tall / 8).max(2);
        let wide = tall / 2;
        let mut at = x;
        for c in text.chars() {
            let Some(digit) = c.to_digit(10) else {
                let dots: &[usize] = if c == ':' {
                    &[tall / 3, tall * 2 / 3]
                } else {
                    &[tall - thick]
                };
                for dot in dots {
                    self.fill(at, y + dot, thick, thick, colour);
                }
                at += thick * 2;
                continue;
            };
            let half = tall / 2;
            // Top, top left, top right, middle, bottom left, bottom right, bottom.
            let strokes = [
                (at, y, wide, thick),
                (at, y, thick, half),
                (at + wide - thick, y, thick, half),
                (at, y + half - thick / 2, wide, thick),
                (at, y + half, thick, tall - half),
                (at + wide - thick, y + half, thick, tall - half),
                (at, y + tall - thick, wide, thick),
            ];
            for (n, (x, y, w, h)) in strokes.into_iter().enumerate() {
                if DIGITS[digit as usize] >> n & 1 == 1 {
                    self.fill(x, y, w, h, colour);
                }
            }
            at += wide + thick;
        }
        at - x
    }

    fn buffer(&self) -> I420Buffer {
        let mut buffer = I420Buffer::new(self.width as u32, self.height as u32);
        let strides = buffer.strides();
        let (y, u, v) = buffer.data_mut();
        let half = self.width / 2;
        for (to, stride, from, width) in [
            (y, strides.0, &self.y, self.width),
            (u, strides.1, &self.u, half),
            (v, strides.2, &self.v, half),
        ] {
            for (to, from) in to.chunks_mut(stride as usize).zip(from.chunks(width)) {
                to[..width].copy_from_slice(from);
            }
        }
        buffer
    }
}

/// Which strokes each digit has, the first in the lowest bit.
const DIGITS: [u8; 10] = [
    0b111_0111, 0b010_0100, 0b101_1101, 0b110_1101, 0b010_1110, 0b110_1011, 0b111_1011, 0b010_0101,
    0b111_1111, 0b110_1111,
];

/// What one drawn screen or window shows.
struct Card {
    /// All that stays the same.
    still: Canvas,
    /// How tall what's written is.
    tall: usize,
    /// The line the time is written on, and the one for the frame's number.
    lines: [usize; 2],
}

impl Card {
    fn new(drawn: &Drawn) -> Self {
        let mut still = Canvas::new(drawn.size, GREY);
        let (width, height) = (still.width, still.height);
        for x in (0..width).step_by(100) {
            still.fill(x, 0, 1, height, LINE);
        }
        for y in (0..height).step_by(100) {
            still.fill(0, y, width, 1, LINE);
        }
        circle(&mut still);
        edge(&mut still);

        let tall = width.min(height) / 12;
        let (ShareTarget::Window(number) | ShareTarget::Screen(number)) = drawn.target else {
            unreachable!("only screens and windows are drawn");
        };
        still.write(&number.to_string(), tall, tall, tall * 2, WHITE);
        // Stripes along the bottom, and the colours above them.
        let (left, across) = (tall, width - tall * 2);
        let stripes = height - tall * 2;
        for (n, wide) in [1, 2, 4, 8].into_iter().enumerate() {
            let from = left + across * n / 4;
            let to = from + across / 4 - tall / 2;
            still.fill(from, stripes, to - from, tall, BLACK);
            for x in (from..to).step_by(wide * 2) {
                still.fill(x, stripes, wide.min(to - x), tall, WHITE);
            }
        }
        for (n, colour) in COLOURS.into_iter().enumerate() {
            let from = left + across * n / COLOURS.len();
            let next = left + across * (n + 1) / COLOURS.len();
            still.fill(from, stripes - tall * 3 / 2, next - from, tall, colour);
        }
        let middle = height / 2;
        Card {
            still,
            tall,
            lines: [middle - tall * 3 / 2, middle + tall / 2],
        }
    }

    /// Frame `n`, drawn `into` the share, `sent` big.
    fn frame(&self, n: u64, into: Duration, sent: FrameSize) -> I420Buffer {
        let mut drawn = self.drawn(n, into).buffer();
        let as_it_is = (drawn.width(), drawn.height()) == (sent.width, sent.height);
        match (
            as_it_is,
            i32::try_from(sent.width),
            i32::try_from(sent.height),
        ) {
            (false, Ok(width), Ok(height)) => drawn.scale(width, height),
            _ => drawn,
        }
    }

    fn drawn(&self, n: u64, into: Duration) -> Canvas {
        let mut canvas = self.still.clone();
        let (width, tall) = (canvas.width, self.tall);
        let millis = usize::try_from(into.as_millis() % 1_000).unwrap_or(0);
        let bar = tall / 2;
        canvas.fill((width - bar) * millis / 1_000, 0, bar, tall / 2, WHITE);

        let seconds = into.as_secs();
        let time = format!("{:02}:{:02}.{millis:03}", seconds / 60 % 100, seconds % 60);
        for (text, line) in [time, format!("{n:06}")].iter().zip(self.lines) {
            canvas.write(text, width / 2 - tall * 5 / 2, line, tall, WHITE);
        }
        canvas
    }
}

/// The edge of the picture, one pixel wide.
fn edge(canvas: &mut Canvas) {
    let (width, height) = (canvas.width, canvas.height);
    canvas.fill(0, 0, width, 1, WHITE);
    canvas.fill(0, height - 1, width, 1, WHITE);
    canvas.fill(0, 0, 1, height, WHITE);
    canvas.fill(width - 1, 0, 1, height, WHITE);
}

/// A circle in the middle, as large as fits between the edges.
fn circle(canvas: &mut Canvas) {
    let radius = canvas.width.min(canvas.height) as f32 * 0.45;
    let middle = (canvas.width as f32 / 2.0, canvas.height as f32 / 2.0);
    let steps = (radius * 8.0) as usize;
    for step in 0..steps {
        let (sin, cos) = (std::f32::consts::TAU * step as f32 / steps as f32).sin_cos();
        let (x, y) = (middle.0 + radius * cos, middle.1 + radius * sin);
        canvas.fill(x as usize, y as usize, 3, 3, WHITE);
    }
}

/// The test screens, noting what each share asked for: what, and whether to hide this app.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct NotesHiding(std::sync::Mutex<Vec<(ShareTarget, bool)>>);

#[cfg(test)]
impl NotesHiding {
    pub(crate) fn told(&self) -> Vec<(ShareTarget, bool)> {
        self.0.lock().expect("no panic").clone()
    }
}

#[cfg(test)]
impl ScreenSource for NotesHiding {
    fn support(&self) -> ShareSupport {
        TestScreens::default().support()
    }

    fn open(
        &self,
        target: ShareTarget,
        hide_app: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        self.0.lock().expect("no panic").push((target, hide_app));
        TestScreens::default().open(target, hide_app, wanted)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use livekit::webrtc::video_source::VideoResolution;
    use livekit::webrtc::video_source::native::NativeVideoSource;
    use yapp_client_core::call::{PreviewSize, SelfView, ShareFrames};

    use super::*;
    use crate::capture::Preview;

    #[test]
    fn only_what_is_drawn_is_offered_and_opened() {
        let screens = TestScreens::default();
        assert_eq!(screens.support().picking, SharePicking::List);
        let offered = screens.sources().unwrap();
        assert_eq!(offered.len(), ALL.len());
        for (source, drawn) in offered.iter().zip(ALL) {
            assert!(source.title.starts_with("Test "), "{}", source.title);
            let open = screens.open(source.target, true, &|| true).unwrap();
            assert_eq!(open.size(), drawn.size);
            assert!(!open.shows_this_app());
            let screen = matches!(source.target, ShareTarget::Screen(_));
            assert_eq!(open.leaves_app_out(), screen);
            let open = screens.open(source.target, false, &|| true).unwrap();
            assert_eq!(
                (open.shows_this_app(), open.leaves_app_out()),
                (screen, false)
            );
        }
        for real in [
            ShareTarget::SystemPicker,
            ShareTarget::Screen(3),
            ShareTarget::Window(1),
        ] {
            let opened = screens.open(real, true, &|| true);
            assert_eq!(opened.err(), Some(CaptureError::NotFound), "{real:?}");
        }
    }

    #[test]
    fn each_program_offered_has_a_name_and_a_sound() {
        let screens = TestScreens::default();
        assert_eq!(screens.programs_support(), OnlySoundSupport::Here);
        let offered = screens.programs().unwrap();
        assert_eq!(offered.len(), PROGRAMS.len());
        for program in offered {
            assert!(program.name.is_some_and(|name| name.starts_with("Test ")));
            assert!(screens.program_sound(program.id).is_some());
        }
        assert!(screens.program_sound(3).is_none());
    }

    #[test]
    fn one_that_fails_says_why() {
        let screens = TestScreens::failing(CaptureError::NotPermitted);
        assert_eq!(screens.sources().unwrap().len(), ALL.len());
        let opened = screens.open(ALL[0].target, true, &|| true);
        assert_eq!(opened.err(), Some(CaptureError::NotPermitted));
    }

    #[test]
    fn every_frame_differs_and_what_shows_sharpness_stays() {
        for drawn in ALL {
            let card = Card::new(&drawn);
            let every = Duration::from_secs(1) / drawn.fps;
            let (first, second) = (card.drawn(0, Duration::ZERO), card.drawn(1, every));
            assert!(first.y != second.y, "{}", drawn.name);
            // The finest stripes: every other pixel, black and white.
            let (tall, width) = (card.tall, first.width);
            let row = (first.height - tall * 3 / 2) * width;
            let stripes = &second.y[row + tall..row + tall + 20];
            let finest = [WHITE[0], BLACK[0]].repeat(10);
            assert_eq!(stripes, finest, "{}", drawn.name);
            // And the edge, all the way round.
            let (last, corner) = (first.y.len() - 1, WHITE[0]);
            assert_eq!([second.y[last], second.y[last - width + 1]], [corner; 2]);
        }
    }

    #[test]
    fn a_frame_is_scaled_to_what_is_sent() {
        let sent = FrameSize {
            width: 640,
            height: 360,
        };
        let frame = Card::new(&ALL[0]).frame(7, Duration::from_secs(1), sent);
        assert_eq!((frame.width(), frame.height()), (640, 360));
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    async fn it_runs_until_dropped() {
        let window = ALL[2];
        let resolution = VideoResolution {
            width: window.size.width,
            height: window.size.height,
        };
        let seen = Arc::new(Mutex::new(0));
        let preview = Preview::default();
        let count = seen.clone();
        let view = SelfView {
            size: PreviewSize {
                width: 64,
                height: 64,
                fps: 60,
            },
            mirrored: false,
        };
        let frames = ShareFrames::new(move |_| *count.lock().unwrap() += 1);
        preview.set(Some((view, frames)));
        let source = NativeVideoSource::new(resolution, true);
        let out = FrameOut::new(source, window.size, |_| {}).with_preview(preview);
        let opened = Opened {
            drawn: window,
            hide_app: true,
        };
        let capture = Box::new(opened).start(out).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while *seen.lock().unwrap() < 5 {
            assert!(Instant::now() < until, "no frames");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(capture);
        // One may be on its way.
        std::thread::sleep(Duration::from_millis(300));
        let then = *seen.lock().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(*seen.lock().unwrap(), then, "drawn on after it was stopped");
    }
}
