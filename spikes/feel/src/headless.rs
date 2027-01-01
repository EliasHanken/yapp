//! Drawing without a window: GPUI's headless platform with the Mac's own text and Metal
//! renderer. A frame here is what the app does for one (build, lay out, paint, encode, hand
//! over to the graphics card), without the wait for the display.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui::*;
use image::RgbaImage;

use crate::dots::{Draw, STATES, State};
use crate::orbs;
use crate::pieces::{self, Balls, DRAWN, Page, SIZE, Shown, Way};
use crate::used;

/// GPUI lets a test only ask for a picture, which waits for the card and copies it back. This
/// takes that as "draw it" and doesn't wait, unless a picture is what's wanted.
struct Renders {
    inner: Box<dyn PlatformHeadlessRenderer>,
    picture: Rc<Cell<bool>>,
}

/// Says whether the next one is to be a picture.
pub struct Draws {
    pub picture: Rc<Cell<bool>>,
}

/// GPUI without windows, drawing as the Mac does.
pub fn context() -> (HeadlessAppContext, Draws) {
    let text = gpui_platform::current_platform(true).text_system();
    let picture = Rc::new(Cell::new(false));
    let wants = picture.clone();
    let cx = HeadlessAppContext::with_platform(text, Arc::new(()), move || {
        let inner = gpui_platform::current_headless_renderer()?;
        let picture = wants.clone();
        Ok(inner
            .map(|inner| Box::new(Renders { inner, picture }) as Box<dyn PlatformHeadlessRenderer>))
    });
    (cx, Draws { picture })
}

impl PlatformHeadlessRenderer for Renders {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> Result<RgbaImage> {
        if self.picture.get() {
            return self.inner.render_scene_to_image(scene, size);
        }
        self.inner.render_scene(scene, size)?;
        Ok(RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> Result<()> {
        self.inner.render_scene(scene, size)
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.inner.sprite_atlas()
    }
}

struct Screen {
    cx: HeadlessAppContext,
    window: WindowHandle<Page>,
    picture: Rc<Cell<bool>>,
    /// How much had been drawn when a frame was last handed over.
    handed: usize,
}

impl Screen {
    fn new() -> Result<Self> {
        let (mut cx, Draws { picture }) = context();
        let window = cx.open_window(size(px(SIZE[0]), px(SIZE[1])), |window, cx| {
            window.activate_window();
            cx.new(Page::new)
        })?;
        Ok(Screen {
            cx,
            window,
            picture,
            handed: 0,
        })
    }

    /// Lets `time` pass, then draws a frame if anything asked for one.
    fn frame(&mut self, time: Duration) -> Result<bool> {
        self.cx.advance_clock(time);
        self.cx.run_until_parked();
        self.cx
            .update_window(self.window.into(), |_, w, cx| w.simulate_next_frame(cx))?;
        let drawn = DRAWN.load(Ordering::Relaxed);
        let drew = std::mem::replace(&mut self.handed, drawn) != drawn;
        if drew {
            self.cx.capture_screenshot(self.window.into())?;
        }
        Ok(drew)
    }

    fn page(&mut self, f: impl FnOnce(&mut Page, &mut Context<Page>)) -> Result<()> {
        self.window.update(&mut self.cx, |page, _, cx| f(page, cx))
    }

    fn still(&mut self) -> Result<RgbaImage> {
        self.picture.set(true);
        let picture = self.cx.capture_screenshot(self.window.into());
        self.picture.set(false);
        picture
    }
}

/// Everything there is to measure: its name, and what starts it and keeps it going, called
/// before each frame.
type Case = (&'static str, fn(&mut Page, usize, &mut Context<Page>));

/// Every how many frames a spring is turned round: about when it has come to rest at 120 Hz.
const TURN: usize = 60;

const CASES: &[Case] = &[
    ("nothing but one view drawn again", |p, _, cx| {
        p.words.update(cx, |_, cx| cx.notify())
    }),
    ("a light round the field", |p, n, cx| {
        if n == 0 {
            p.composer.update(cx, |c, cx| {
                c.ai = true;
                cx.notify()
            })
        }
    }),
    ("b orb as a path", |p, n, cx| orb(p, n, Way::Path, cx)),
    ("b orb as a picture, 240 px", |p, n, cx| {
        orb(p, n, Way::Picture(240), cx)
    }),
    ("b orb as a picture, 120 px", |p, n, cx| {
        orb(p, n, Way::Picture(120), cx)
    }),
    (
        "c+d field becomes AI field, turned round midway",
        |p, n, cx| {
            if n.is_multiple_of(TURN / 3) {
                p.composer.update(cx, |c, cx| {
                    c.ai = !c.ai;
                    cx.notify()
                })
            }
        },
    ),
    ("c card becomes a page", |p, n, cx| {
        if n.is_multiple_of(TURN) {
            p.card.update(cx, |c, cx| {
                c.open = !c.open;
                cx.notify()
            })
        }
    }),
    ("e menu grows from its button", |p, n, cx| {
        if n.is_multiple_of(TURN) {
            p.menu.update(cx, |c, cx| {
                c.open = !c.open;
                cx.notify()
            })
        }
    }),
    ("f words out of focus", |p, n, cx| {
        if n.is_multiple_of(TURN) {
            p.words.update(cx, |c, cx| {
                c.second = !c.second;
                cx.notify()
            })
        }
    }),
    ("light and orb (path) together", |p, n, cx| {
        orb(p, n, Way::Path, cx);
        if n == 0 {
            p.composer.update(cx, |c, cx| {
                c.ai = true;
                cx.notify()
            })
        }
    }),
];

fn orb(page: &mut Page, n: usize, way: Way, cx: &mut Context<Page>) {
    if n == 0 {
        page.orb.update(cx, |orb, cx| {
            orb.way = way;
            cx.notify();
        })
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// As fast as it goes: what one frame costs.
pub fn numbers() -> Result<()> {
    each(CASES)?;
    rest()
}

fn each(cases: &[Case]) -> Result<()> {
    const FRAMES: usize = 1200;
    let tick = Duration::from_micros(8_334);
    println!(
        "{:<50} {:>6} {:>8} {:>8} {:>8} {:>9} {:>8}",
        "per frame, ms", "drawn", "middle", "95 %", "slowest", "processor", "+ card"
    );
    let mut still = None;
    for (name, each) in cases {
        let mut screen = Screen::new()?;
        for _ in 0..30 {
            screen.frame(tick)?;
        }
        // Once through before it counts, for the letters' first shaping.
        for n in 0..2 * TURN {
            screen.page(|p, cx| each(p, n, cx))?;
            screen.frame(tick)?;
        }
        let (mut took, mut drew) = (Vec::with_capacity(FRAMES), 0);
        let before = used();
        for n in 0..FRAMES {
            let at = Instant::now();
            screen.page(|p, cx| each(p, n + 2 * TURN, cx))?;
            if screen.frame(tick)? {
                drew += 1;
                took.push(at.elapsed());
            }
        }
        let processor = ms(used() - before) / drew.max(1) as f64;
        took.sort();
        // What the graphics card adds, roughly: a picture waited for and copied back, less the
        // same of the page standing still.
        let mut waited = Vec::new();
        for n in 0..240 {
            screen.page(|p, cx| each(p, n + 2 * TURN + FRAMES, cx))?;
            screen.cx.advance_clock(tick);
            screen.cx.run_until_parked();
            screen
                .cx
                .update_window(screen.window.into(), |_, w, cx| w.simulate_next_frame(cx))?;
            let at = Instant::now();
            screen.still()?;
            waited.push(at.elapsed());
        }
        waited.sort();
        let waited = ms(waited[waited.len() / 2]);
        let still = *still.get_or_insert(waited);
        let at = |part: f64| ms(took[((took.len() - 1) as f64 * part) as usize]);
        println!(
            "{name:<50} {drew:>6} {:>8.3} {:>8.3} {:>8.3} {processor:>9.3} {:>8.3}",
            at(0.5),
            at(0.95),
            at(1.0),
            waited - still
        );
    }
    Ok(())
}

/// That nothing is drawn once all has come to rest, and with less motion.
fn rest() -> Result<()> {
    let tick = Duration::from_micros(8_334);
    let all = |p: &mut Page, on: bool, cx: &mut Context<Page>| {
        p.composer.update(cx, |c, cx| {
            c.ai = on;
            cx.notify()
        });
        p.card.update(cx, |c, cx| {
            c.open = on;
            cx.notify()
        });
        p.menu.update(cx, |c, cx| {
            c.open = on;
            cx.notify()
        });
        p.words.update(cx, |c, cx| {
            c.second = on;
            cx.notify()
        });
        p.orb.update(cx, |o, cx| {
            o.way = if on { Way::Path } else { Way::Off };
            cx.notify()
        });
    };
    for less in [false, true] {
        let mut screen = Screen::new()?;
        screen.cx.update(|cx| cx.set_reduce_motion(less));
        for on in [true, false] {
            screen.page(|p, cx| all(p, on, cx))?;
            let (mut drew, mut last) = (0, 0);
            for n in 0..1200 {
                if screen.frame(tick)? {
                    drew += 1;
                    last = n + 1;
                }
            }
            println!(
                "less motion {less}, everything {}: {drew} of 1200 frames drawn, the last after {:.0} ms",
                if on { "on" } else { "off" },
                last as f64 * 8.334
            );
        }
    }
    Ok(())
}

/// At the pace of a display, in real time: how much of one core it takes.
pub fn paced() -> Result<()> {
    at_pace(CASES)
}

fn at_pace(cases: &[Case]) -> Result<()> {
    const LONG: Duration = Duration::from_secs(4);
    println!(
        "{:<50} {:>10} {:>10} {:>10} {:>18}",
        "% of one core", "120 a s", "60 a s", "30 a s", "drawn a s, of 60"
    );
    let run =
        |each: Option<fn(&mut Page, usize, &mut Context<Page>)>, rate: u32| -> Result<(f64, f64)> {
            let tick = Duration::from_secs(1) / rate;
            // Springs turn round by time: as often at each pace.
            let by_time = (120 / rate) as usize;
            let mut screen = Screen::new()?;
            for n in 0..60 {
                if let Some(each) = each {
                    screen.page(|p, cx| each(p, n * by_time, cx))?;
                }
                screen.frame(tick)?;
            }
            let (start, before) = (Instant::now(), used());
            let (mut n, mut drew) = (60, 0);
            while start.elapsed() < LONG {
                if let Some(each) = each {
                    screen.page(|p, cx| each(p, n * by_time, cx))?;
                }
                drew += screen.frame(tick)? as usize;
                n += 1;
                std::thread::sleep((tick * (n as u32 - 60)).saturating_sub(start.elapsed()));
            }
            let long = start.elapsed().as_secs_f64();
            let busy = (used() - before).as_secs_f64() / long * 100.0;
            Ok((busy, drew as f64 / long))
        };
    let row = |name: &str, each| -> Result<()> {
        let (fast, (middle, drawn), slow) = (run(each, 120)?.0, run(each, 60)?, run(each, 30)?.0);
        println!("{name:<50} {fast:>10.2} {middle:>10.2} {slow:>10.2} {drawn:>18.1}");
        Ok(())
    };
    row("at rest (only our own asking whether to draw)", None)?;
    for (name, each) in cases {
        row(name, Some(*each))?;
    }
    Ok(())
}

/// Turns `balls` on at the first frame, all in `state` if there is one.
fn balls(balls: &Entity<Balls>, n: usize, state: Option<State>, cx: &mut Context<Page>) {
    if n == 0 {
        balls.update(cx, |b, cx| {
            b.on = true;
            if b.shown == Shown::One {
                // The big one alone.
                b.balls.truncate(1);
            }
            if let Some(state) = state {
                b.show(state, cx);
            }
            cx.notify();
        })
    }
}

const BALLS: &[Case] = &[
    ("nothing but one view drawn again", |p, _, cx| {
        p.words.update(cx, |_, cx| cx.notify())
    }),
    ("big ball, working", |p, n, cx| balls(&p.big, n, None, cx)),
    ("big ball, reasoning with two", |p, n, cx| {
        balls(&p.big, n, Some(State::Twins), cx)
    }),
    ("big ball, scrolling", |p, n, cx| {
        balls(&p.big, n, Some(State::Scroll), cx)
    }),
    ("big ball, a new state every 1/3 s", |p, n, cx| {
        balls(&p.big, n, None, cx);
        if n.is_multiple_of(40) {
            p.big
                .update(cx, |b, cx| b.show(b.balls[0].state.next(), cx))
        }
    }),
    ("ten small, each another state", |p, n, cx| {
        balls(&p.ten, n, None, cx)
    }),
    ("ten small, all working", |p, n, cx| {
        balls(&p.ten, n, Some(State::Working), cx)
    }),
    ("every state at once (58 balls)", |p, n, cx| {
        balls(&p.grid, n, None, cx)
    }),
];

/// What may stand for hours.
const LONG: &[Case] = &[
    ("ten small, idle", |p, n, cx| {
        balls(&p.ten, n, Some(State::Idle), cx)
    }),
    ("ten small, idle with a blink", |p, n, cx| {
        balls(&p.ten, n, Some(State::Blink), cx)
    }),
    ("ten small, waiting", |p, n, cx| {
        balls(&p.ten, n, Some(State::Waiting), cx)
    }),
    ("ten small, waiting for your yes", |p, n, cx| {
        balls(&p.ten, n, Some(State::YourYes), cx)
    }),
    ("ten small, stuck", |p, n, cx| {
        balls(&p.ten, n, Some(State::Stuck), cx)
    }),
    ("ten small, in the background", |p, n, cx| {
        balls(&p.ten, n, Some(State::Background), cx)
    }),
    ("ten small, done", |p, n, cx| {
        balls(&p.ten, n, Some(State::Done), cx)
    }),
    ("big ball, idle", |p, n, cx| {
        balls(&p.big, n, Some(State::Idle), cx)
    }),
    ("big ball, waiting for your yes", |p, n, cx| {
        balls(&p.big, n, Some(State::YourYes), cx)
    }),
];

/// When a state looks most like itself: how long its lap is and how far into it, in seconds.
fn best(state: State) -> (f64, f64) {
    match state {
        State::Working => (1.7, 0.6),
        State::Gyro | State::Squeeze => (2.6, 0.65),
        State::Searching => (1.8, 1.2),
        State::Lighthouse => (2.5, 1.3),
        State::Using | State::Tap => (1.4, 0.95),
        State::Scroll => (1.5, 0.15),
        State::Type => (orbs::paragraph() as f64 / 1000.0, 3.7),
        State::Zoom => (2.6, 1.0),
        State::Snap => (2.6, 2.14),
        State::Record => (1.2, 1.15),
        State::Compacting | State::Fuse => (2.8, 1.1),
        State::Waiting => (24.0, 8.5),
        State::Blink => (7.0, 0.27),
        State::Reading => (5.0, 2.4),
        State::Editing => (3.4, 1.35),
        State::Helpers => (4.6, 2.3),
        State::YourYes => (4.0, 0.7),
        State::Stuck => (8.0, 0.45),
        _ => (1.0, 0.0),
    }
}

/// The thinking ball: its pictures into `to`, then its numbers.
pub fn dots(to: &Path, numbers: bool) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let tick = Duration::from_micros(16_667);
    let on = |screen: &mut Screen| {
        screen.page(|p, cx| {
            for b in [&p.big, &p.ten] {
                b.update(cx, |b, cx| {
                    b.on = true;
                    cx.notify()
                })
            }
        })
    };
    let pass = |screen: &mut Screen, frames: usize| -> Result<()> {
        (0..frames).try_for_each(|_| screen.frame(tick).map(|_| ()))
    };
    let mut screen = Screen::new()?;
    on(&mut screen)?;
    let (mut row, mut moving) = (vec![], vec![]);
    for state in STATES {
        screen.page(|p, cx| p.big.update(cx, |b, cx| b.show(state, cx)))?;
        pass(&mut screen, 90)?;
        let (long, at) = best(state);
        for _ in 0..1500 {
            let now = screen
                .window
                .update(&mut screen.cx, |p, _, cx| p.big.read(cx).time())?;
            if (now - at).rem_euclid(long) < 0.018 {
                break;
            }
            pass(&mut screen, 1)?;
        }
        let [x, y, w, _] = pieces::BIG;
        row.push(cut(&screen.still()?, [x, y, w, 236.0]));
        // An eighth of its own lap from one to the next.
        let each = ((long.clamp(1.2, 8.0) / 8.0 * 60.0) as usize).max(1);
        for _ in 0..8 {
            moving.push(cut(
                &screen.still()?,
                [BALL[0] - 5.0, BALL[1] - 5.0, 150.0, 150.0],
            ));
            pass(&mut screen, each)?;
        }
    }
    sheet(&row, 6, &to.join("dots-states.png"))?;
    let half =
        |p: &RgbaImage| image::imageops::resize(p, 150, 150, image::imageops::FilterType::Triangle);
    let moving: Vec<_> = moving.iter().map(half).collect();
    sheet(&moving, 16, &to.join("dots-moving.png"))?;

    // From one to the next, and turned to a third on the way.
    let mut row = vec![];
    for (from, to, third) in [
        (State::Reasoning, State::Using, None),
        (State::Searching, State::Done, None),
        (State::Background, State::Editing, None),
        (State::Working, State::Helpers, Some(State::Type)),
    ] {
        screen.page(|p, cx| p.big.update(cx, |b, cx| b.show(from, cx)))?;
        pass(&mut screen, 120)?;
        screen.page(|p, cx| p.big.update(cx, |b, cx| b.show(to, cx)))?;
        for n in 0..10 {
            if let (5, Some(third)) = (n, third) {
                screen.page(|p, cx| p.big.update(cx, |b, cx| b.show(third, cx)))?;
            }
            row.push(cut(
                &screen.still()?,
                [BALL[0] - 5.0, BALL[1] - 5.0, 150.0, 150.0],
            ));
            pass(&mut screen, 3)?;
        }
    }
    sheet(&row, 10, &to.join("dots-morph.png"))?;
    screen.page(|p, cx| p.big.update(cx, |b, cx| b.show(State::Searching, cx)))?;
    pass(&mut screen, 60)?;
    sheet(&[screen.still()?], 1, &to.join("dots-page.png"))?;
    screen.page(Page::turn_grid)?;
    pass(&mut screen, 60)?;
    sheet(&[screen.still()?], 1, &to.join("dots-grid.png"))?;

    // Ten states at 20 px on an ordinary display, each pixel drawn eight wide: our way to draw
    // them over that with a computed picture.
    let mut all = vec![];
    for way in [Draw::Icons, Draw::Picture] {
        let mut screen = Screen::new()?;
        screen
            .cx
            .simulate_window_scale_factor_change(screen.window.into(), 1.0);
        on(&mut screen)?;
        screen.page(|p, cx| {
            p.ten
                .update(cx, |b, _| b.balls.iter_mut().for_each(|b| b.draw = way))
        })?;
        pass(&mut screen, 75)?;
        let [x, y, ..] = pieces::TEN.map(|v| v as u32);
        let whole = screen.still()?;
        for i in 0..10 {
            let one = image::imageops::crop_imm(&whole, x - 2, y - 2 + 34 * i, 24, 24).to_image();
            let wide = image::imageops::FilterType::Nearest;
            all.push(image::imageops::resize(&one, 192, 192, wide));
        }
    }
    sheet(&all, 10, &to.join("dots-20px-1x.png"))?;

    // Nothing once the check is there, and one frame a change with less motion.
    for less in [false, true] {
        let mut screen = Screen::new()?;
        screen.cx.update(|cx| cx.set_reduce_motion(less));
        on(&mut screen)?;
        screen.page(|p, cx| p.ten.update(cx, |b, _| b.on = false))?;
        pass(&mut screen, 60)?;
        screen.page(|p, cx| p.big.update(cx, |b, cx| b.show(State::Done, cx)))?;
        let (mut drew, mut last) = (0, 0);
        for n in 0..600 {
            if screen.frame(tick)? {
                (drew, last) = (drew + 1, n + 1);
            }
        }
        println!(
            "less motion {less}, to Done: {drew} of 600 frames drawn, the last after {:.0} ms",
            last as f64 * 16.667
        );
    }
    // All frames only while it moves quickly: two laps of each.
    for (state, long) in [(State::Blink, 14), (State::Stuck, 16)] {
        let mut screen = Screen::new()?;
        screen.page(|p, cx| balls(&p.big, 0, Some(state), cx))?;
        pass(&mut screen, 60)?;
        let (mut drew, mut most) = (0, 0);
        for _ in 0..long * 2 {
            let mut half = 0;
            for _ in 0..30 {
                half += screen.frame(tick)? as usize;
            }
            (drew, most) = (drew + half, most.max(half));
        }
        println!("{state:?}: {drew} frames in {long} s, at most {most} in half a second");
    }
    if numbers {
        each(BALLS)?;
        at_pace(BALLS)?;
        at_pace(LONG)?;
    }
    Ok(())
}

/// Where the big ball itself is.
const BALL: [f32; 2] = [pieces::BIG[0] + 30.0, pieces::BIG[1]];

/// Cuts `[x, y, w, h]` (px) out of a picture at 2x.
fn cut(picture: &RgbaImage, [x, y, w, h]: [f32; 4]) -> RgbaImage {
    let at = |v: f32| (v * 2.0).max(0.0) as u32;
    image::imageops::crop_imm(picture, at(x), at(y), at(w), at(h)).to_image()
}

/// Several pictures in one, `across` in a row.
fn sheet(pictures: &[RgbaImage], across: u32, to: &Path) -> Result<()> {
    let (w, h) = pictures[0].dimensions();
    let down = (pictures.len() as u32).div_ceil(across);
    let mut all = RgbaImage::new(w * across, h * down);
    for (i, picture) in pictures.iter().enumerate() {
        let i = i as u32;
        image::imageops::replace(
            &mut all,
            picture,
            (i % across * w) as i64,
            (i / across * h) as i64,
        );
    }
    for p in all.pixels_mut() {
        p.0[3] = 255;
    }
    all.save(to)?;
    println!("{}", to.display());
    Ok(())
}

pub fn stills(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let tick = Duration::from_micros(16_667);
    let around = |[x, y, w, h]: [f32; 4], m: f32| [x - m, y - m, w + 2.0 * m, h + 2.0 * m];
    let mut screen = Screen::new()?;
    screen.frame(tick)?;

    // (a) (c) (d): on, turned round on the way, and on again; then the light round.
    let high = Rc::new(Cell::new(0.0));
    let hands = high.clone();
    screen.page(move |p, cx| p.composer.update(cx, |c, _| c.high = hands))?;
    let (mut row, mut trace) = (vec![], vec![]);
    for n in 0..90 {
        if n == 0 || n == 9 || n == 14 {
            screen.page(|p, cx| {
                p.composer.update(cx, |c, cx| {
                    c.ai = !c.ai;
                    cx.notify()
                })
            })?;
        }
        screen.frame(tick)?;
        trace.push(high.get());
        if [0, 3, 6, 8, 11, 13, 16, 20, 40].contains(&n) {
            row.push(cut(&screen.still()?, around(pieces::COMPOSER, 48.0)));
        }
    }
    sheet(&row, 3, &to.join("field-becomes-ai.png"))?;
    println!(
        "field's height every 16.7 ms, turned round at 9 and 14: {:?}",
        trace.iter().take(45).map(|h| h.round()).collect::<Vec<_>>()
    );
    let mut row = vec![];
    for _ in 0..4 {
        for _ in 0..70 {
            screen.frame(tick)?;
        }
        row.push(cut(&screen.still()?, around(pieces::COMPOSER, 48.0)));
    }
    sheet(&row, 2, &to.join("light.png"))?;

    // The switch's pill, every 33 ms: to AI, and turned round on the way.
    let mut row = vec![];
    for turned in [None, Some(4)] {
        let mut screen = Screen::new()?;
        screen.frame(tick)?;
        for n in 0..10 {
            if n == 0 || Some(n) == turned {
                screen.page(|p, cx| {
                    p.composer.update(cx, |c, cx| {
                        c.ai = !c.ai;
                        cx.notify()
                    })
                })?;
            }
            let [x, y, w, h] = pieces::COMPOSER;
            row.push(cut(
                &screen.still()?,
                [x + w - 116.0, y + h - 45.0, 110.0, 42.0],
            ));
            screen.frame(tick)?;
            screen.frame(tick)?;
        }
    }
    sheet(&row, 10, &to.join("switch-glides.png"))?;

    for (way, name) in [
        (Way::Path, "orb-path.png"),
        (Way::Picture(240), "orb-picture.png"),
        (Way::Picture(120), "orb-picture-half.png"),
    ] {
        let mut screen = Screen::new()?;
        screen.page(|p, cx| orb(p, 0, way, cx))?;
        let mut row = vec![];
        for _ in 0..8 {
            row.push(cut(&screen.still()?, around(pieces::ORB, 10.0)));
            for _ in 0..22 {
                screen.frame(tick)?;
            }
        }
        sheet(&row, 8, &to.join(name))?;
    }

    let grown = |name: &str,
                 place: [f32; 4],
                 at: &[usize],
                 across: u32,
                 turn: fn(&mut Page, &mut Context<Page>)|
     -> Result<()> {
        let mut screen = Screen::new()?;
        screen.frame(tick)?;
        let mut row = vec![];
        screen.page(turn)?;
        for n in 0..=*at.last().unwrap_or(&0) {
            screen.frame(tick)?;
            if at.contains(&n) {
                row.push(cut(&screen.still()?, place));
            }
        }
        sheet(&row, across, &to.join(name))
    };
    grown(
        "menu.png",
        around(pieces::MENU, 6.0),
        &[0, 3, 5, 7, 9, 12, 30],
        7,
        |p, cx| {
            p.menu.update(cx, |m, cx| {
                m.open = true;
                cx.notify()
            })
        },
    )?;
    grown(
        "card-becomes-page.png",
        around(pieces::CARDS, 6.0),
        &[0, 5, 8, 11, 15, 40],
        3,
        |p, cx| {
            p.card.update(cx, |m, cx| {
                m.open = true;
                cx.notify()
            })
        },
    )?;
    grown(
        "words.png",
        around(pieces::WORDS, 12.0),
        &[0, 4, 7, 9, 12, 15, 40],
        7,
        |p, cx| {
            p.words.update(cx, |m, cx| {
                m.second = true;
                cx.notify()
            })
        },
    )?;

    screen.page(|p, cx| orb(p, 0, Way::Path, cx))?;
    for _ in 0..40 {
        screen.frame(tick)?;
    }
    sheet(&[screen.still()?], 1, &to.join("whole.png"))
}
