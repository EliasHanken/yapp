//! That Windows' outline is the one `tract` finds, and that `tract` takes over from it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use yapp_client_core::call::BackgroundPicture;

use super::super::finder::By;
use super::super::ladder::FRESH;
use super::super::model::Selfie;
use super::super::{Applied, Effects, Finders, Looks, selfie};
use super::*;

pub(super) const FRAME: Duration = Duration::from_micros(33_333);
/// Only a thread that hangs takes this long, on any computer.
const HUNG: Duration = Duration::from_secs(120);

/// Somebody at a desk, drawn: head and shoulders around `middle` (0..=1 across), `near` times
/// as large as usual. Nobody at all without one.
pub(super) fn drawn(size: (usize, usize), person: Option<(f32, f32)>) -> I420 {
    const W: usize = 640;
    const H: usize = 360;
    let round = |x: f32, y: f32, (cx, cy): (f32, f32), (rx, ry): (f32, f32)| {
        ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) < 1.0
    };
    let colour = |i: usize| -> [u8; 3] {
        let (x, y) = ((i % W) as f32 / H as f32, (i / W) as f32 / H as f32);
        if let Some((middle, near)) = person {
            let x = (x - middle * W as f32 / H as f32) / near;
            let y = (y - 1.0) / near + 1.0;
            let eye = |side: f32| round(x, y, (side * 0.055, 0.40), (0.018, 0.011));
            if eye(1.0) || eye(-1.0) {
                return [45, 35, 30];
            }
            if round(x, y, (0.0, 0.52), (0.045, 0.013)) {
                return [165, 85, 80];
            }
            if round(x, y, (0.0, 0.45), (0.016, 0.04)) {
                return [195, 145, 120];
            }
            if round(x, y, (0.0, 0.43), (0.125, 0.17)) && y > 0.33 {
                return [221, 172, 145];
            }
            if round(x, y, (0.0, 0.38), (0.145, 0.17)) && y < 0.46 {
                return [62, 42, 32];
            }
            if x.abs() < 0.065 && (0.5..0.72).contains(&y) {
                return [200, 150, 125];
            }
            if round(x, y, (0.0, 1.02), (0.37, 0.34)) {
                return [52, 78, 120];
            }
        }
        // A wall, lighter to one side, and a shelf.
        if (0.18..0.22).contains(&y) && x > 1.1 {
            return [120, 92, 66];
        }
        let light = 168.0 + 30.0 * x - 20.0 * y;
        [light as u8, (light * 0.97) as u8, (light * 0.9) as u8]
    };
    let rgb = (0..W * H).flat_map(colour).collect();
    let picture = BackgroundPicture::new(W as u32, H as u32, rgb).expect("a picture");
    I420::from_picture(&picture, size.0, size.1)
}

/// How much of `found` is a person, 0..=1.
pub(super) fn share(found: &Outline) -> f64 {
    let person = found.pixels.iter().filter(|&&p| p >= 128).count();
    person as f64 / found.pixels.len() as f64
}

/// How far two outlines are apart where they differ most, of 255.
pub(super) fn apart(a: &Outline, b: &Outline) -> u8 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let pixels = a.pixels.iter().zip(&b.pixels);
    pixels.map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
}

/// Size, shape and meaning: whoever uses a mask can't tell who made it.
#[test]
fn windows_finds_the_same_outline_as_tract() {
    if !recent_enough() {
        return; // Windows 10
    }
    let (mut windows, mut ours) = (WindowsMl::load().unwrap(), Selfie::load().unwrap());
    let mut last = None;
    for size in [(1280, 720), (640, 360), (960, 720)] {
        for person in [
            Some((0.5, 1.0)),
            Some((0.3, 0.8)),
            None,
            Some((0.72, 1.25)),
            Some((0.2, 1.1)),
        ] {
            let frame = drawn(size, person);
            let (found, want) = (windows.find(&frame).unwrap(), ours.find(&frame).unwrap());
            assert_eq!((found.w, found.h), (MASK_W, MASK_H));
            let most = apart(&found, &want);
            assert!(most <= 2, "{most} of 255 apart, {person:?} at {size:?}");
            match person {
                Some(_) => assert!(share(&want) > 0.05, "{person:?} at {size:?} isn't seen"),
                None => assert!(share(&want) < 0.01, "somebody in an empty room"),
            }
            assert_ne!(last.as_ref(), Some(&found), "the outline before, once more");
            last = Some(found);
        }
    }
}

/// Windows' outline, until it's told to hang.
struct Hangs {
    windows: WindowsMl,
    hang: Arc<AtomicBool>,
}

impl Segmenter for Hangs {
    fn segment(&mut self, frame: &I420, of: Of) -> Result<Outline, String> {
        while self.hang.load(Ordering::SeqCst) {
            thread::park();
        }
        self.windows.segment(frame, of)
    }
}

/// An effect asking `system` first and `tract` behind it. No time passes for it but what the
/// pictures' own clock says, so a busy computer changes nothing.
fn asking(system: MakeSegmenter) -> Effects {
    let finders = Finders {
        system: Some(system),
        ..selfie()
    };
    let mut effects = Effects::new(Looks::default(), finders, Arc::new(|_| {}));
    effects.took = |_| Duration::ZERO;
    effects
}

/// Sends `frame`, captured `at`; then waits for the mask being made, unless it `hangs`.
fn sent(effects: &mut Effects, frame: &I420, at: Instant, hangs: bool) {
    let made = matches!(effects.apply(&frame.to_buffer(), at), Applied::Made(out) if out != frame);
    assert!(made, "a picture went out as captured, or not at all");
    let from = Instant::now();
    while let Some(masks) = &effects.masks
        && !(hangs || masks.idle() || masks.broken().is_some())
    {
        assert!(from.elapsed() < HUNG);
        thread::sleep(Duration::from_millis(1));
    }
}

/// Sends pictures from number `n` on until the mask in hand is `tract`'s own.
fn until_ours(effects: &mut Effects, frame: &I420, at: impl Fn(u32) -> Instant, mut n: u32) {
    let (want, from) = (Selfie::load().unwrap().find(frame).unwrap(), Instant::now());
    let since = at(n);
    while !matches!(&effects.mask, Some(mask) if mask.of.at >= since && mask.outline == want) {
        sent(effects, frame, at(n), false);
        assert_eq!(effects.finder.by(), By::Ours);
        assert!(from.elapsed() < HUNG, "no outline of ours");
        n += 1;
    }
}

#[test]
fn when_windows_hangs_tract_takes_over_within_the_limit() {
    if !recent_enough() {
        return; // Windows 10
    }
    let hang = Arc::new(AtomicBool::new(false));
    let told = hang.clone();
    let mut effects = asking(Arc::new(move || {
        let (windows, hang) = (WindowsMl::load()?, told.clone());
        Ok(Box::new(Hangs { windows, hang }))
    }));
    let (frame, start) = (drawn((640, 360), Some((0.5, 1.0))), Instant::now());
    let at = |n| start + FRAME * n;
    for n in 0..5 {
        sent(&mut effects, &frame, at(n), false);
        assert_eq!(effects.finder.by(), By::Own, "picture {n}");
    }
    assert!(effects.mask.is_some(), "Windows' outline came");

    hang.store(true, Ordering::SeqCst);
    let mut n = 5;
    while effects.finder.by() != By::Ours {
        assert!(at(n) - at(5) <= FRESH + FRAME, "asked at picture 5, still");
        sent(&mut effects, &frame, at(n), true);
        n += 1;
    }
    assert!(at(n - 1) - at(5) > FRESH, "not given up too early");
    until_ours(&mut effects, &frame, at, n);
}

/// A Windows without Windows ML, or one that can't read the model.
#[test]
fn where_windows_ml_is_missing_it_is_tract_from_the_start() {
    let missing = || Err("no Windows.AI.MachineLearning".to_string());
    let mut effects = asking(Arc::new(missing));
    let (frame, start) = (drawn((640, 360), Some((0.5, 1.0))), Instant::now());
    let at = |n| start + FRAME * n;
    sent(&mut effects, &frame, at(0), false);
    sent(&mut effects, &frame, at(1), false);
    until_ours(&mut effects, &frame, at, 2);
}
