//! "Never unblurred" (camera plan, "Privacy and security"): whatever the mask thread
//! does (slow, stuck, panicking, failing to load, never answering), no frame leaving the
//! effects is the frame as captured; without a fresh mask it is the background alone.
//! Frames carry a known pattern (gradients and per-pixel noise), so a blurred one can't
//! pass for the original by chance.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use livekit::webrtc::prelude::I420Buffer;

use yapp_client_core::call::{BlurStrength, CameraHold};

use super::masks::Segmenter;
use super::model::{MASK_H, MASK_W};
use super::*;

const W: usize = 320;
const H: usize = 176;
const FRAME: Duration = Duration::from_micros(33_333);
/// A test mask's time: long enough that the frame it's asked for doesn't see it.
const MASK_TIME: Duration = Duration::from_millis(30);

/// A mask with a person in the middle third: some pixels kept, most replaced.
fn person_mask() -> Vec<u8> {
    let mut mask = vec![0u8; MASK_W * MASK_H];
    for y in MASK_H / 3..2 * MASK_H / 3 {
        for x in MASK_W / 3..2 * MASK_W / 3 {
            mask[y * MASK_W + x] = 255;
        }
    }
    mask
}

/// What a test segmenter does.
#[derive(Clone)]
enum Fake {
    /// Answers after this long.
    Slow(Duration),
    /// Never returns from its first mask.
    Stuck,
    /// Panics on its first mask.
    Panics,
    /// Errs on its first mask.
    Errs,
    /// Doesn't load.
    NoLoad,
    /// Never finishes loading: the thread never answers.
    Silent,
}

struct FakeSegmenter(Fake);

impl Segmenter for FakeSegmenter {
    fn segment(&mut self, _: &[f32], mask: &mut [u8]) -> Result<(), String> {
        match self.0 {
            Fake::Slow(long) => thread::sleep(long),
            Fake::Stuck => park_forever(),
            Fake::Panics => panic!("a model bug"),
            Fake::Errs => return Err("a model error".into()),
            Fake::NoLoad | Fake::Silent => unreachable!("never made"),
        }
        mask.copy_from_slice(&person_mask());
        Ok(())
    }
}

fn park_forever() -> ! {
    let (_keep, never) = mpsc::channel::<()>();
    let _ = never.recv();
    unreachable!("the sender is never dropped while this waits")
}

fn make(fake: Fake) -> MakeSegmenter {
    Arc::new(move || match fake {
        Fake::NoLoad => Err("no model".into()),
        Fake::Silent => park_forever(),
        _ => Ok(Box::new(FakeSegmenter(fake.clone()))),
    })
}

/// Effects with `look` and `fake`, and what they told.
fn effects(
    look: CameraLook,
    fake: Fake,
) -> (
    Effects,
    Looks,
    Arc<Mutex<Vec<Option<CameraEffectFallback>>>>,
) {
    let looks = Looks::default();
    looks.set(look);
    let told = Arc::new(Mutex::new(Vec::new()));
    let tell = told.clone();
    let mut effects = Effects::new(
        looks.clone(),
        make(fake),
        Arc::new(move |f| tell.lock().unwrap().push(f)),
    );
    // Not this build's own speed, which is a debug one's.
    effects.took = |_| Duration::ZERO;
    (effects, looks, told)
}

/// A test camera frame: gradients and noise, different for each `n`.
fn camera_frame(n: u32) -> (I420, I420Buffer) {
    camera_frame_of(n, W, H)
}

fn camera_frame_of(n: u32, width: usize, height: usize) -> (I420, I420Buffer) {
    let mut frame = I420::new(width, height);
    frame.fill_pattern(n + 1);
    let buffer = frame.to_buffer();
    (frame, buffer)
}

fn strong() -> CameraLook {
    CameraLook::Blur(BlurStrength::STRONG)
}

fn picture() -> Arc<BackgroundPicture> {
    let rgb = (0..1280 * 720)
        .flat_map(|i| [(i % 251) as u8, 90, 200])
        .collect();
    Arc::new(BackgroundPicture::new(1280, 720, rgb).unwrap())
}

/// What each kind of output looks like for `frame`, made apart from the effects.
fn fully(frame: &I420, background: &Background) -> I420 {
    let mut out = I420::new(frame.width, frame.height);
    Compositor::new(frame.width, frame.height).fully(frame, background, &mut out);
    out
}

fn composited(frame: &I420, background: &Background) -> I420 {
    let mut out = I420::new(frame.width, frame.height);
    Compositor::new(frame.width, frame.height).composite(
        frame,
        &person_mask(),
        background,
        &mut out,
    );
    out
}

/// How much of `frame`'s fine detail is in `out`, in the left sixth, where no test mask
/// has a person: 1 is all of it, 0 none.
fn room_shown(frame: &I420, out: &I420) -> f64 {
    let (mut both, mut all) = (0.0, 0.0);
    let rows = |of: &I420| -> Vec<Vec<f64>> {
        of.y.chunks_exact(of.width)
            .map(|row| {
                let steps = row[..of.width / 6].windows(2);
                steps.map(|w| f64::from(w[1]) - f64::from(w[0])).collect()
            })
            .collect()
    };
    for (frame, out) in rows(frame).iter().flatten().zip(rows(out).iter().flatten()) {
        both += frame * out;
        all += frame * frame;
    }
    both / all
}

/// The frame sent, which must not show the room captured.
fn sent(effects: &mut Effects, n: u32, now: Instant) -> (I420, I420) {
    sent_of(effects, n, (W, H), now)
}

fn sent_of(effects: &mut Effects, n: u32, size: (usize, usize), now: Instant) -> (I420, I420) {
    let (frame, buffer) = camera_frame_of(n, size.0, size.1);
    let out = match effects.apply(&buffer, now) {
        Applied::Made(out) => out.clone(),
        Applied::AsCaptured => panic!("frame {n} sent as captured"),
        Applied::Nothing => panic!("frame {n} not sent"),
    };
    assert_ne!(out, frame, "frame {n} is the room as captured");
    let shown = room_shown(&frame, &out);
    assert!(
        shown < 0.05,
        "frame {n} shows {shown:.2} of the room's detail"
    );
    (frame, out)
}

/// Until the mask thread is as `far` says, however slow the machine.
fn wait_until(effects: &Effects, far: impl Fn(&MaskThread) -> bool) {
    let from = Instant::now();
    while !effects.masks.as_ref().is_some_and(&far) {
        assert!(from.elapsed() < Duration::from_secs(20), "it never was");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Until the thread has nothing left to do.
fn wait_for_a_mask_asked_for(effects: &Effects) {
    let from = Instant::now();
    while !effects.masks.as_ref().is_some_and(MaskThread::idle) {
        assert!(from.elapsed() < Duration::from_secs(20), "no mask");
        thread::sleep(Duration::from_millis(1));
    }
}

fn wait_for_a_mask(effects: &Effects) {
    wait_until(effects, MaskThread::has_mask);
}

/// For a segmenter that never gives a usable mask: 12 s of frames at 30 a second (past
/// giving up), each fully blurred, never the frame. Returns what was told.
fn always_fully_blurred(fake: Fake) -> Vec<Option<CameraEffectFallback>> {
    let ends = matches!(fake, Fake::Panics | Fake::Errs | Fake::NoLoad);
    let (mut effects, _, told) = effects(strong(), fake);
    let start = Instant::now();
    let background = Background::Blur { radius: STRONG };
    for n in 0..360 {
        let (frame, out) = sent(&mut effects, n, start + FRAME * n);
        assert_eq!(out, fully(&frame, &background), "frame {n}");
        if n == 0 && ends {
            // The frames' clock is made up: it mustn't run ahead of the thread.
            wait_until(&effects, |masks| masks.broken().is_some());
        }
    }
    told.lock().unwrap().clone()
}

#[test]
fn a_segmenter_that_never_answers_gives_a_fully_blurred_picture_never_the_room() {
    let told = always_fully_blurred(Fake::Silent);
    assert_eq!(
        told.last(),
        Some(&Some(CameraEffectFallback::TooSlow)),
        "gave up, and said so: {told:?}"
    );
}

#[test]
fn a_stuck_segmenter_gives_a_fully_blurred_picture_never_the_room() {
    let told = always_fully_blurred(Fake::Stuck);
    assert_eq!(told.last(), Some(&Some(CameraEffectFallback::TooSlow)));
}

#[test]
fn a_panicking_failing_or_missing_model_gives_a_fully_blurred_picture_never_the_room() {
    for fake in [Fake::Panics, Fake::Errs, Fake::NoLoad] {
        let told = always_fully_blurred(fake);
        assert_eq!(told, [Some(CameraEffectFallback::Unavailable)]);
    }
}

/// Masks take 150 ms, so they're 150 to 300 ms old when used: frames with one 250 ms or
/// younger are composited, the rest fully blurred, and none is the room. Real time.
#[test]
fn a_late_mask_gives_a_fully_blurred_frame_never_the_raw_one() {
    let (mut effects, _, _) = effects(strong(), Fake::Slow(Duration::from_millis(150)));
    let background = Background::Blur { radius: STRONG };
    let (mut kept, mut blurred) = (0, 0);
    // The thread may take a while to start.
    sent(&mut effects, 0, Instant::now());
    wait_for_a_mask(&effects);
    for n in 1..=120 {
        let (frame, out) = sent(&mut effects, n, Instant::now());
        if out == fully(&frame, &background) {
            blurred += 1;
        } else {
            assert_eq!(out, composited(&frame, &background), "frame {n}");
            kept += 1;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        kept > 0 && blurred > 0,
        "{kept} composited, {blurred} fully blurred"
    );
}

#[test]
fn nothing_is_sent_as_captured_before_the_first_mask() {
    let (mut effects, _, _) = effects(strong(), Fake::Slow(MASK_TIME));
    let start = Instant::now();
    let background = Background::Blur { radius: STRONG };
    let (frame, out) = sent(&mut effects, 0, start);
    assert_eq!(
        out,
        fully(&frame, &background),
        "the first frame waits for no mask"
    );
    wait_for_a_mask(&effects);
    let (frame, out) = sent(&mut effects, 1, start + FRAME);
    assert_eq!(
        out,
        composited(&frame, &background),
        "then the mask is used"
    );
}

#[test]
fn an_image_background_without_a_fresh_mask_is_the_image_alone() {
    let picture = picture();
    let (mut effects, _, _) = effects(CameraLook::Image(picture.clone()), Fake::Stuck);
    let image = I420::from_picture(&picture, W, H);
    for n in 0..10 {
        let (_, out) = sent(&mut effects, n, Instant::now());
        assert_eq!(out, image);
    }
}

#[test]
fn switching_effects_never_passes_through_the_room() {
    let picture = picture();
    let (mut effects, looks, _) = effects(strong(), Fake::Slow(MASK_TIME));
    let start = Instant::now();
    sent(&mut effects, 0, start);
    wait_for_a_mask(&effects);
    sent(&mut effects, 1, start + FRAME);

    // To an image: the fresh mask goes on being used, with the image behind.
    looks.set(CameraLook::Image(picture.clone()));
    let image = I420::from_picture(&picture, W, H);
    let (frame, out) = sent(&mut effects, 2, start + 2 * FRAME);
    assert_eq!(out, composited(&frame, &Background::Image(&image)));

    // To None, chosen: as captured.
    looks.set(CameraLook::None);
    let (_, buffer) = camera_frame(3);
    assert!(matches!(
        effects.apply(&buffer, start + 3 * FRAME),
        Applied::AsCaptured
    ));

    // Back to blur: no mask from before None is used; fully blurred until a new one.
    looks.set(CameraLook::Blur(BlurStrength::LIGHT));
    let (frame, out) = sent(&mut effects, 4, start + 4 * FRAME);
    assert_eq!(
        out,
        fully(
            &frame,
            &Background::Blur {
                radius: radius(BlurStrength::LIGHT)
            }
        )
    );
}

/// A camera that changes its picture's shape: the outline of the last one would lie
/// anywhere on the new one, and let part of the room through.
#[test]
fn a_mask_is_never_used_on_a_frame_of_another_size() {
    let (mut effects, _, _) = effects(strong(), Fake::Slow(MASK_TIME));
    let start = Instant::now();
    let background = Background::Blur { radius: STRONG };
    let other = (240, H);
    sent(&mut effects, 0, start);
    wait_for_a_mask(&effects);
    let (frame, out) = sent(&mut effects, 1, start + FRAME);
    assert_eq!(out, composited(&frame, &background));

    // The mask in hand is of the other size.
    let (frame, out) = sent_of(&mut effects, 2, other, start + 2 * FRAME);
    assert_eq!(out, fully(&frame, &background), "the mask in hand");
    // Back before the mask asked for just now is there: it's of the other size too.
    wait_for_a_mask(&effects);
    let (frame, out) = sent(&mut effects, 3, start + 3 * FRAME);
    assert_eq!(
        out,
        fully(&frame, &background),
        "the mask that was being made"
    );
    wait_for_a_mask(&effects);
    let (frame, out) = sent(&mut effects, 4, start + 4 * FRAME);
    assert_eq!(
        out,
        composited(&frame, &background),
        "then one of this size"
    );
}

/// Two sizes scaled down to the same one may still show different parts of the room.
#[test]
fn a_mask_is_never_used_on_a_frame_captured_at_another_size() {
    let (mut effects, _, _) = effects(strong(), Fake::Slow(MASK_TIME));
    let start = Instant::now();
    let big = |n, width, height| camera_frame_of(n, width, height).1;
    effects.apply(&big(0, 1920, 1080), start);
    wait_for_a_mask(&effects);
    effects.apply(&big(1, 1920, 1080), start + FRAME);
    assert!(effects.mask.is_some());
    effects.apply(&big(2, 2560, 1440), start + 2 * FRAME);
    assert_eq!((effects.frame.width, effects.frame.height), (1280, 720));
    assert!(effects.mask.is_none());
}

/// Which of `count` frames, 30 a second, a mask is asked for on `step`, if each mask is
/// there `late` frames after it was asked for.
fn asked_for(step: usize, count: u32, late: u32) -> Vec<u32> {
    let (start, mut next) = (Instant::now(), None);
    let mut asked: Vec<u32> = Vec::new();
    for n in 0..count {
        // Cameras tick unevenly: up to 2 ms early or late.
        let at = start + FRAME * n + Duration::from_millis([2, 0, 4, 1, 3][n as usize % 5]);
        let free = asked.last().is_none_or(|last| n >= last + late);
        if free && mask_due(&mut next, at, STEPS[step].every) {
            asked.push(n);
        }
    }
    asked
}

#[test]
fn a_mask_is_asked_for_as_often_as_the_step_says() {
    // Ten a second is every third frame, and 7.5 every fourth: not one frame later because
    // the camera's clock and ours differ by a hair.
    let gaps = |asked: Vec<u32>| -> Vec<u32> { asked.windows(2).map(|w| w[1] - w[0]).collect() };
    assert_eq!(gaps(asked_for(0, 300, 1)), [3; 99]);
    assert_eq!(gaps(asked_for(1, 300, 1)), [4; 74]);
}

/// Masks that take 125 ms: the last frame before the next one uses one 233 ms old, just in
/// time. A frame's wait more and it's too old, so asking less often made it worse.
#[test]
fn a_mask_of_125_ms_is_still_in_time_when_asked_for_less_often() {
    for step in [0, 1] {
        let asked = asked_for(step, 300, 4);
        assert!(asked.windows(2).all(|w| w[1] - w[0] == 4), "{asked:?}");
    }
}

/// Too long over each frame: a smaller picture, and still the effect. Quick again: the
/// full one, after a pause.
#[test]
fn compositing_too_slowly_makes_the_picture_smaller_until_its_quick_again() {
    let (mut effects, _, told) = effects(strong(), Fake::Slow(Duration::ZERO));
    effects.took = |_| ladder::BUDGET * 3 / 2;
    let start = Instant::now();
    let mut now = start;
    while now < start + 4 * ladder::WINDOW {
        sent(&mut effects, 0, now);
        wait_for_a_mask_asked_for(&effects);
        now += Duration::from_millis(100);
    }
    assert_eq!(
        *told.lock().unwrap(),
        [Some(CameraEffectFallback::Reduced)],
        "made smaller once, and never gave up"
    );
    assert_eq!(effects.ladder.step(), Some(STEPS[2]));

    effects.took = |_| Duration::ZERO;
    while now < start + ladder::COOL_DOWN + 3 * ladder::WINDOW {
        sent(&mut effects, 0, now);
        wait_for_a_mask_asked_for(&effects);
        now += Duration::from_millis(200);
    }
    assert_eq!(told.lock().unwrap().last(), Some(&None));
    assert_eq!(effects.ladder.step(), Some(STEPS[0]));
}

#[test]
fn too_slow_never_becomes_no_effect_and_tries_again_after_the_cool_down() {
    let (mut effects, _, told) = effects(strong(), Fake::Stuck);
    let start = Instant::now();
    let mut at = start;
    // Every frame late: three windows step down and give up.
    while told.lock().unwrap().last() != Some(&Some(CameraEffectFallback::TooSlow)) {
        sent(&mut effects, 0, at);
        at += FRAME;
        assert!(at < start + 4 * ladder::WINDOW, "gave up by now");
    }
    // Given up: still the effect, fully blurred, for the whole cool-down.
    let gave_up = at;
    while at < gave_up + ladder::COOL_DOWN {
        sent(&mut effects, 1, at);
        at += FRAME * 10;
    }
    // Then a fresh start: the app hears it runs as chosen again.
    sent(&mut effects, 2, gave_up + ladder::COOL_DOWN);
    assert_eq!(told.lock().unwrap().last(), Some(&None));
}

#[test]
fn no_effect_is_sent_as_captured_only_when_chosen() {
    let (mut effects, _, told) = effects(CameraLook::None, Fake::Stuck);
    let (_, buffer) = camera_frame(0);
    assert!(matches!(
        effects.apply(&buffer, Instant::now()),
        Applied::AsCaptured
    ));
    assert!(told.lock().unwrap().is_empty());
    // And the default, before anyone says, is strong blur.
    let mut effects = Effects::new(Looks::default(), make(Fake::Stuck), Arc::new(|_| {}));
    let (frame, out) = sent(&mut effects, 0, Instant::now());
    assert_eq!(out, fully(&frame, &Background::Blur { radius: STRONG }));
}

mod through_the_stage {
    use yapp_client_core::call::{Picture, PreviewSize, SelfView, ShareFrame, ShareFrames};

    use super::*;
    use crate::camera::stage::Stage;
    use crate::capture::{CameraSource, FrameSize, Preview, TestCamera};

    const HD: FrameSize = FrameSize {
        width: 1280,
        height: 720,
    };

    /// The sharpest edge along a row: the most two neighbouring pixels differ (green of
    /// BGRA). The test camera's bars and time stamp have hard edges.
    fn sharpest_edge(frame: &ShareFrame) -> u8 {
        let Picture::Bgra(bgra) = &frame.picture else {
            panic!("BGRA expected")
        };
        let width = frame.width as usize * 4;
        bgra.chunks_exact(width)
            .flat_map(|row| {
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p[1])
                    .collect::<Vec<_>>()
                    .windows(2)
                    .map(|w| w[0].abs_diff(w[1]))
                    .max()
            })
            .max()
            .unwrap_or(0)
    }

    /// The test camera through a stage with `effects`, drawn at full size as sent: the
    /// first `wanted` frames that came out, however long this computer takes over them.
    async fn sent_by_the_test_camera(effects: Effects, wanted: usize) -> Vec<ShareFrame> {
        let preview = Preview::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let keep = seen.clone();
        let size = PreviewSize {
            width: HD.width,
            height: HD.height,
            fps: 30,
        };
        preview.set(Some((
            SelfView {
                size,
                mirrored: false,
            },
            ShareFrames::new(move |f| keep.lock().unwrap().push(f)),
        )));
        let (stage, _track) = Stage::new(HD, preview, effects);
        let camera = TestCamera::default();
        let capture = camera
            .start(None, stage.input(30, |_| {}), CameraHold::new())
            .unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        while seen.lock().unwrap().len() < wanted {
            assert!(Instant::now() < until, "no {wanted} frames came");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(capture);
        std::mem::take(&mut *seen.lock().unwrap())
    }

    // A video source needs a runtime to be made in.
    #[tokio::test]
    async fn the_test_camera_goes_out_fully_blurred_through_the_stage_until_a_mask_comes() {
        let raw = sent_by_the_test_camera(Effects::none(), 3).await;
        let silent = Effects::new(Looks::default(), make(Fake::Silent), Arc::new(|_| {}));
        let blurred = sent_by_the_test_camera(silent, 3).await;
        let sharpest = blurred.iter().map(sharpest_edge).max().unwrap();
        let softest_raw = raw.iter().map(sharpest_edge).min().unwrap();
        assert!(
            u32::from(sharpest) * 4 < u32::from(softest_raw),
            "the sharpest edge blurred: {sharpest}, against {softest_raw} as captured"
        );
    }

    /// Process CPU time so far (`ps`), and resident memory in MB.
    fn cpu_and_memory() -> (Duration, f64) {
        let out = std::process::Command::new("ps")
            .args(["-o", "time=,rss=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let mut fields = text.split_whitespace();
        let time = fields.next().unwrap();
        let (minutes, seconds) = time.split_once(':').unwrap();
        let secs = minutes.parse::<f64>().unwrap() * 60.0 + seconds.parse::<f64>().unwrap();
        let rss_kb: f64 = fields.next().unwrap().parse().unwrap();
        (Duration::from_secs_f64(secs), rss_kb / 1024.0)
    }

    fn percentiles(mut times: Vec<f64>) -> String {
        times.sort_by(f64::total_cmp);
        let at = |p: f64| times[((p / 100.0) * (times.len() - 1) as f64).round() as usize];
        format!(
            "median {:.2} ms, p99 {:.2} ms, max {:.2} ms (n={})",
            at(50.0),
            at(99.0),
            times[times.len() - 1],
            times.len()
        )
    }

    fn looks() -> [(&'static str, CameraLook); 4] {
        let rgb = backgrounds_like_picture();
        [
            ("none", CameraLook::None),
            ("light blur", CameraLook::Blur(BlurStrength::LIGHT)),
            ("strong blur", CameraLook::Blur(BlurStrength::STRONG)),
            ("image", CameraLook::Image(rgb)),
        ]
    }

    fn backgrounds_like_picture() -> Arc<BackgroundPicture> {
        let rgb = (0..1280 * 720)
            .flat_map(|i: u32| [(i % 1280 / 5) as u8, (i / 1280 / 3) as u8, 160])
            .collect();
        Arc::new(BackgroundPicture::new(1280, 720, rgb).unwrap())
    }

    /// By hand, in release (docs/benchmarks/camera.md):
    /// `cargo test --release -p yapp-media-livekit --lib bench_camera_effects -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "a benchmark, run by hand in release"]
    async fn bench_camera_effects() {
        // 1. The model alone, one thread.
        let mut model = Selfie::load().unwrap();
        let mut input = vec![0.0; MASK_W * MASK_H * 3];
        let mut mask = vec![0u8; MASK_W * MASK_H];
        let mut times = Vec::new();
        for n in 0..320u32 {
            let mut frame = I420::new(1280, 720);
            frame.fill_pattern(n % 8 + 1);
            model_input(&frame, &mut input);
            let t = Instant::now();
            model.segment(&input, &mut mask).unwrap();
            if n >= 20 {
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
        }
        println!("mask (Selfie::segment, one thread): {}", percentiles(times));

        // 2. Each look through the real stage: the time a frame spends in it (what the
        // effect adds to the picture's delay), frames paced at 30 a second.
        for (name, look) in looks() {
            let effects_looks = Looks::default();
            effects_looks.set(look);
            let effects = Effects::new(effects_looks, selfie(), Arc::new(|_| {}));
            let (stage, _track) = Stage::new(HD, Preview::default(), effects);
            let into = stage.input(30, |_| {});
            let frames: Vec<I420Buffer> = (0..8u32)
                .map(|n| {
                    let mut f = I420::new(1280, 720);
                    f.fill_pattern(n + 1);
                    f.to_buffer()
                })
                .collect();
            let mut times = Vec::new();
            let mut next = Instant::now();
            for n in 0..450usize {
                let buffer = frames[n % frames.len()].clone_for_bench();
                let t = Instant::now();
                into.frame(buffer);
                if n >= 30 {
                    times.push(t.elapsed().as_secs_f64() * 1e3);
                }
                next += FRAME;
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
            println!("stage push, 720p, {name}: {}", percentiles(times));
        }

        // 3. The test camera into the stage for 20 s per look: CPU of the whole process
        // (painting, converting, masks, compositing, libwebrtc's source) and memory.
        for (name, look) in looks() {
            let effects_looks = Looks::default();
            effects_looks.set(look);
            let effects = Effects::new(effects_looks, selfie(), Arc::new(|_| {}));
            let (stage, _track) = Stage::new(HD, Preview::default(), effects);
            let camera = TestCamera::default();
            let capture = camera
                .start(None, stage.input(30, |_| {}), CameraHold::new())
                .unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
            let (cpu0, _) = cpu_and_memory();
            let t = Instant::now();
            tokio::time::sleep(Duration::from_secs(20)).await;
            let (cpu1, rss) = cpu_and_memory();
            let wall = t.elapsed();
            drop(capture);
            println!(
                "test camera 720p30 into the stage, {name}: {:.1}% of one core, {rss:.0} MB resident",
                (cpu1 - cpu0).as_secs_f64() / wall.as_secs_f64() * 100.0
            );
        }
    }

    trait CloneForBench {
        fn clone_for_bench(&self) -> I420Buffer;
    }

    impl CloneForBench for I420Buffer {
        fn clone_for_bench(&self) -> I420Buffer {
            let mut out = I420Buffer::new(self.width(), self.height());
            let (y, u, v) = self.data();
            let (oy, ou, ov) = out.data_mut();
            oy.copy_from_slice(y);
            ou.copy_from_slice(u);
            ov.copy_from_slice(v);
            out
        }
    }
}
