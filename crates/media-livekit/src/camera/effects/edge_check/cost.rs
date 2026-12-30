//! What the effect costs: how long each frame of someone moving keeps the camera's thread,
//! with the real model making masks beside it. By hand, in release; it opens no camera:
//! `cargo test --release -p yapp-media-livekit --lib measure_camera_cost -- --ignored --nocapture`
//!
//! `YAPP_COST_LOOK=strong` measures that look alone, as the first in its process, which is
//! how someone gets it: on Linux whatever comes first can be far slower than what follows
//! (`docs/research/camera-edges.md`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::I420Buffer;
use yapp_client_core::call::{BackgroundPicture, BlurStrength, CameraLook};

use super::super::ladder::{FRESH, Ladder, STEPS};
use super::super::masks::Segmenter;
use super::super::model::{MASK_H, MASK_W, Selfie};
use super::super::{Effects, Looks, model_input, selfie};
use super::FRAMES;
use super::scene::scenes;

const FRAME: Duration = Duration::from_micros(33_333);
/// Frames counted for each look and size, after some to warm up.
const COUNTED: usize = 330;
const WARM_UP: usize = 30;

#[test]
#[ignore = "a measurement of the effect's cost, run by hand in release"]
fn measure_camera_cost() {
    let scene = scenes().into_iter().find(|s| s.name == "light, leaning");
    let scene = scene.expect("the scene of someone leaning over");
    let shots: Vec<_> = (0..FRAMES).map(|n| scene.shot(n as u32).frame).collect();
    let frames: Vec<I420Buffer> = shots.iter().map(|frame| frame.to_buffer()).collect();
    println!(
        "{} threads, {} build",
        std::thread::available_parallelism().map_or(0, |n| n.get()),
        if cfg!(debug_assertions) {
            "unoptimised"
        } else {
            "release"
        },
    );

    let mut model = Selfie::load().expect("the model loads");
    let mut input = vec![0.0; MASK_W * MASK_H * 3];
    let mut mask = vec![0; MASK_W * MASK_H];
    let masks = shots.iter().map(|frame| {
        model_input(frame, &mut input);
        let from = Instant::now();
        model.segment(&input, &mut mask).expect("a mask");
        from.elapsed().as_secs_f64() * 1e3
    });
    let masks = sorted(masks.collect());
    println!(
        "one mask: median {:.1} ms, 95th {:.1} ms",
        at(&masks, 0.5),
        at(&masks, 0.95)
    );

    let only = std::env::var("YAPP_COST_LOOK").unwrap_or_default();
    println!(
        "{:<22}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}{:>10}",
        "ms a frame", "median", "95th", "most", ">8 ms", ">12 ms", ">16 ms", "no mask"
    );
    let rgb = (0..1280 * 720).flat_map(|i| [(i % 1280 / 5) as u8, 90, 160]);
    let picture = BackgroundPicture::new(1280, 720, rgb.collect()).expect("a picture");
    for (name, look) in [
        ("light blur", CameraLook::Blur(BlurStrength::Light)),
        ("strong blur", CameraLook::Blur(BlurStrength::Strong)),
        ("a picture", CameraLook::Image(Arc::new(picture))),
    ] {
        if !name.contains(&only) {
            continue;
        }
        for step in [0, STEPS.len() - 1] {
            let (times, without) = cost(&frames, look.clone(), step);
            let over = |ms: f64| {
                let over = times.iter().filter(|t| **t > ms).count();
                format!("{:.1}%", over as f64 * 100.0 / times.len() as f64)
            };
            println!(
                "{:<22}{:>8.2}{:>8.2}{:>8.2}{:>8}{:>8}{:>8}{:>10}",
                format!("{name}, {}p", STEPS[step].max.1),
                at(&times, 0.5),
                at(&times, 0.95),
                at(&times, 1.0),
                over(8.0),
                over(12.0),
                over(16.0),
                format!("{without}/{}", times.len()),
            );
        }
    }
}

/// How long each frame took at the ladder's `step`, in ms and sorted, and how many had no
/// fresh mask: those are cheaper.
fn cost(frames: &[I420Buffer], look: CameraLook, step: usize) -> (Vec<f64>, usize) {
    let looks = Looks::default();
    looks.set(look);
    let mut effects = Effects::new(looks, selfie(), Arc::new(|_| {}));
    let (mut times, mut without) = (Vec::with_capacity(COUNTED), 0);
    let mut next = Instant::now();
    // There and back again, so nobody jumps.
    let round = (0..frames.len()).chain((1..frames.len() - 1).rev()).cycle();
    for (n, i) in round.take(WARM_UP + COUNTED).enumerate() {
        let now = Instant::now();
        effects.apply(&frames[i], now);
        let took = now.elapsed();
        if n >= WARM_UP {
            times.push(took.as_secs_f64() * 1e3);
            let mask = effects.mask.as_ref();
            without += usize::from(mask.is_none_or(|m| now.duration_since(m.of.at) > FRESH));
        }
        // Held there: it's this step that's measured.
        effects.ladder = Ladder::at(step);
        next += FRAME;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    (sorted(times), without)
}

fn sorted(mut times: Vec<f64>) -> Vec<f64> {
    times.sort_by(f64::total_cmp);
    times
}

/// The value `share` of all are at or below.
fn at(sorted: &[f64], share: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * share).round() as usize]
}
