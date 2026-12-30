//! The edge check: the real model and the real compositor over drawn people whose
//! outline is known ([`scene`]), scored ([`measure`]) and, if wanted, drawn. By hand, in
//! release; it opens no camera (docs/benchmarks/camera.md):
//! `YAPP_EDGE_PICTURES=/some/folder cargo test --release -p yapp-media-livekit --lib measure_camera_edges -- --ignored --nocapture`

mod cost;
mod measure;
mod scene;

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::compositor::{Background, Compositor, STRONG, model_input};
use super::frame::I420;
use super::masks::Segmenter;
use super::model::{MASK_H, MASK_W, Selfie};
use measure::{Made, Score, matte_of, score};
use scene::{H, Scene, Shot, W, scenes};

/// Frames of each scene, 30 a second.
const FRAMES: usize = 40;
/// A mask is made from every third frame (10 a second), or as soon as the last is there.
const EVERY: usize = 3;
/// How many frames later it's there: one where a mask takes less than 33 ms, as on the
/// reference Mac when it isn't busy; more where it takes longer.
const LATER: [usize; 4] = [1, 2, 3, 4];
/// Frames before scoring starts: the mask settles.
const SETTLE: usize = 6;
/// The frame pictures are drawn of.
const DRAWN: usize = 32;

/// A scene's frames and the model's masks of them.
struct Take {
    name: String,
    shots: Vec<Shot>,
    masks: Vec<Vec<u8>>,
}

impl Take {
    fn new(scene: &Scene, model: &mut Selfie) -> Take {
        let shots: Vec<Shot> = (0..FRAMES).map(|n| scene.shot(n as u32)).collect();
        let mut input = vec![0.0; MASK_W * MASK_H * 3];
        let masks = shots.iter().map(|shot| {
            let mut mask = vec![0u8; MASK_W * MASK_H];
            model_input(&shot.frame, &mut input);
            model.segment(&input, &mut mask).expect("a mask");
            mask
        });
        Take {
            name: scene.name.replace(", ", "-"),
            masks: masks.collect(),
            shots,
        }
    }
}

#[test]
#[ignore = "a measurement with the real model over drawn people, run by hand in release"]
fn measure_camera_edges() {
    let pictures = std::env::var_os("YAPP_EDGE_PICTURES").map(PathBuf::from);
    let mut model = Selfie::load().expect("the model loads");
    println!(
        "{:<18}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}",
        "", "off", "jagged", "shown", "lost", "halo", "fringe", "flicker", "worst", "ms"
    );
    for scene in scenes() {
        let take = Take::new(&scene, &mut model);
        for later in LATER {
            let (score, worst, ms) = scored(&take, later, pictures.as_deref());
            let numbers: String = score.values().iter().map(|v| format!("{v:>8.2}")).collect();
            println!("{:<17}{later}{numbers}{worst:>8.2}{ms:>8.2}", take.name);
        }
    }
}

/// The mean score over a take with masks there `later`, in frames, the most room shown in
/// one, and the median time for a blurred frame.
fn scored(take: &Take, later: usize, pictures: Option<&Path>) -> (Score, f64, f64) {
    let (black, white, image) = (flat(16), flat(235), backdrop());
    let blur = || Background::Blur { radius: STRONG };
    let looks = [
        Background::Image(&black),
        Background::Image(&white),
        blur(),
        Background::Image(&image),
    ];
    let mut compositors: [Compositor; 4] = std::array::from_fn(|_| Compositor::new(W, H));
    let mut outs: [I420; 4] = std::array::from_fn(|_| I420::new(W, H));
    let mut room = I420::new(W, H);
    let mut alone = Compositor::new(W, H);
    let mut before: Option<Vec<f32>> = None;
    let (mut total, mut worst, mut times) = (Score::default(), 0.0f64, Vec::new());
    for (n, shot) in take.shots.iter().enumerate() {
        let every = EVERY.max(later);
        let mask = n.checked_sub(later).map(|n| &take.masks[n / every * every]);
        for ((compositor, look), out) in compositors.iter_mut().zip(&looks).zip(&mut outs) {
            match mask {
                Some(mask) => {
                    let from = Instant::now();
                    compositor.composite(&shot.frame, mask, look, out);
                    if matches!(look, Background::Blur { .. }) {
                        times.push(from.elapsed().as_secs_f64() * 1e3);
                    }
                }
                None => compositor.fully(&shot.frame, look, out),
            }
            if n.is_multiple_of(every) {
                compositor.asked();
            }
        }
        let Some(mask) = mask else {
            continue;
        };
        let made = Made {
            matte: matte_of(&outs[0], &outs[1]),
            blurred: &outs[2],
            pictured: &outs[3],
        };
        if n >= SETTLE {
            alone.fully(&shot.room, &blur(), &mut room);
            let past = before.as_deref().map(|matte| (&take.shots[n - 1], matte));
            let score = score(shot, &made, &room, &image, past);
            worst = worst.max(score.shown);
            total.add(score);
        }
        if let (Some(folder), DRAWN) = (pictures, n) {
            let file = |kind| folder.join(format!("{}-{later}-{kind}.bmp", take.name));
            save(&file("camera"), &shot.frame);
            save_mask(&file("mask"), mask);
            save(&file("blur"), made.blurred);
            save(&file("image"), made.pictured);
        }
        before = Some(made.matte);
    }
    times.sort_by(f64::total_cmp);
    (total.over(FRAMES - SETTLE), worst, times[times.len() / 2])
}

fn flat(luma: u8) -> I420 {
    let mut out = I420::new(W, H);
    out.y.fill(luma);
    out
}

/// A drawn background: smooth, light, and greener than any person here.
fn backdrop() -> I420 {
    let mut out = I420::new(W, H);
    for (i, y) in out.y.iter_mut().enumerate() {
        *y = (120 + (i / W) * 70 / H + (i % W) * 20 / W) as u8;
    }
    out.u.fill(112);
    out.v.fill(96);
    out
}

fn save_mask(path: &Path, mask: &[u8]) {
    let mut out = I420::new(MASK_W, MASK_H);
    for (y, &m) in out.y.iter_mut().zip(mask) {
        *y = (16 + u32::from(m) * 219 / 255) as u8;
    }
    save(path, &out);
}

/// `picture` as a BMP: the plainest file there is, so no crate is needed for it.
fn save(path: &Path, picture: &I420) {
    let (w, h) = (picture.width, picture.height);
    let mut file = Vec::with_capacity(54 + w * h * 3);
    file.extend(b"BM");
    for v in [(54 + w * h * 3) as u32, 0, 54, 40, w as u32, h as u32] {
        file.extend(v.to_le_bytes());
    }
    file.extend([1, 0, 24, 0]);
    file.extend([0; 24]);
    for y in (0..h).rev() {
        for x in 0..w {
            let i = (y / 2) * (w / 2) + x / 2;
            let c = 1.164 * (f32::from(picture.y[y * w + x]) - 16.0);
            let d = f32::from(picture.u[i]) - 128.0;
            let e = f32::from(picture.v[i]) - 128.0;
            let bgr = [c + 2.017 * d, c - 0.392 * d - 0.813 * e, c + 1.596 * e];
            file.extend(bgr.map(|v| v.clamp(0.0, 255.0) as u8));
        }
    }
    std::fs::write(path, file).expect("the picture is written");
}
