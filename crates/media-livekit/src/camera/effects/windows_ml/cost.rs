//! What finding you costs on this computer, by `tract` as today and by Windows ML, in about a
//! minute. By hand, in release. Drawn pictures only: no camera, no window, no network.
//! `cargo test --release -p yapp-media-livekit --lib measure_outline_by_windows -- --ignored --nocapture`
//!
//! For a computer that doesn't build YAPP: docs/benchmarks/camera.md.

use std::process::Command;
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::I420Buffer;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

use super::super::model::Selfie;
use super::super::{Effects, Finders, Looks, selfie};
use super::tests::{FRAME, apart, drawn, share};
use super::*;

/// What an outline may take: then each picture can have its own (#1021).
const GOAL: f64 = 16.0;

#[test]
#[ignore = "a measurement of this computer, run by hand in release"]
fn measure_outline_by_windows() {
    println!("{}", computer());
    // Somebody moving a little to and fro.
    let frames: Vec<I420> = (0..30)
        .map(|n| (n as f32 / 30.0 * std::f32::consts::TAU).sin())
        .map(|to| drawn((1280, 720), Some((0.5 + 0.08 * to, 1.0 + 0.05 * to))))
        .collect();

    let from = Instant::now();
    let mut ours = Selfie::load().expect("our model on tract");
    println!("tract is ready after {:.0} ms", ms(from));
    let from = Instant::now();
    let mut windows = match WindowsMl::load() {
        Ok(windows) => Some(windows),
        Err(why) => {
            println!("Windows ML CAN'T BE USED HERE: {why}");
            None
        }
    };
    println!("Windows ML after {:.0} ms", ms(from));

    println!(
        "\n{:<28}{:>8}{:>8}{:>8}{:>8}{:>9}{:>10}",
        "ms an outline", "median", "95th", "99th", "most", ">16 ms", "of a core"
    );
    let find = |frame: &I420| drop(ours.find(frame).expect("an outline"));
    outlines("tract, 10 a second (today)", &frames, 3, 12, find);
    if let Some(windows) = &mut windows {
        let find = |frame: &I420| drop(windows.find(frame).expect("an outline"));
        let median = outlines("Windows ML, 30 a second", &frames, 1, 20, find);
        let said = if median < GOAL { "reached" } else { "MISSED" };
        println!("The goal, under {GOAL:.0} ms: {said}");

        let pairs = frames.iter().map(|frame| {
            let (a, b) = (windows.find(frame).unwrap(), ours.find(frame).unwrap());
            (apart(&a, &b), share(&b))
        });
        let (most, least) = pairs.fold((0, 1.0f64), |(most, least), (apart, seen)| {
            (most.max(apart), least.min(seen))
        });
        println!(
            "The same outline: at most {most} of 255 apart ({:.0}% of the picture is a person)",
            least * 100.0
        );
    }

    println!(
        "\n{:<28}{:>8}{:>8}{:>8}{:>8}{:>9}{:>10}",
        "ms a picture, whole effect", "median", "95th", "99th", "most", "own", "of a core"
    );
    whole("as today", &frames, selfie());
    if windows.is_some() {
        let system = Some(maker());
        whole("with Windows ML", &frames, Finders { system, ..selfie() });
    }
    println!("\n{}", power());
}

/// An outline of every `every`th picture, for so many `seconds`. The median time.
fn outlines(
    name: &str,
    frames: &[I420],
    every: u32,
    seconds: u32,
    mut find: impl FnMut(&I420),
) -> f64 {
    find(&frames[0]); // the first sets itself up
    let mut times = Vec::new();
    let core = paced(frames, every, seconds, |frame| {
        let from = Instant::now();
        find(frame);
        times.push(ms(from));
    });
    times.sort_by(f64::total_cmp);
    let over = times.iter().filter(|&&took| took > GOAL).count();
    line(name, &times, over as f64 / times.len() as f64, core);
    at(&times, 0.5)
}

/// The whole effect, 30 pictures a second for ten seconds: how long each keeps the camera's
/// thread, the waiting for its own outline in it, and how many had that.
fn whole(name: &str, frames: &[I420], finders: Finders) {
    let buffers: Vec<I420Buffer> = frames.iter().map(I420::to_buffer).collect();
    let mut effects = Effects::new(Looks::default(), finders, Arc::new(|_| {}));
    let (mut times, mut own, mut n) = (Vec::new(), 0, 0);
    let mut one = |times: &mut Vec<f64>, own: &mut u32| {
        let now = Instant::now();
        effects.apply(&buffers[n % buffers.len()], now);
        times.push(ms(now));
        *own += u32::from(effects.mask.as_ref().is_some_and(|mask| mask.of.at == now));
        n += 1;
    };
    paced(frames, 1, 1, |_| one(&mut Vec::new(), &mut 0)); // it sets itself up
    let core = paced(frames, 1, 10, |_| one(&mut times, &mut own));
    times.sort_by(f64::total_cmp);
    line(name, &times, f64::from(own) / times.len() as f64, core);
    println!("{:<28}{:?}", "", effects.finder.by());
}

/// `each` for every `every`th of `frames`, 30 a second, for so many `seconds`: how much of
/// one core that took, 0..=1.
fn paced(frames: &[I420], every: u32, seconds: u32, mut each: impl FnMut(&I420)) -> f64 {
    let (start, before) = (Instant::now(), processor());
    for n in (0..30 * seconds).step_by(every as usize) {
        each(&frames[n as usize % frames.len()]);
        sleep((start + FRAME * (n + every)).saturating_duration_since(Instant::now()));
    }
    (processor() - before).as_secs_f64() / start.elapsed().as_secs_f64()
}

fn line(name: &str, sorted: &[f64], share: f64, core: f64) {
    let times = [0.5, 0.95, 0.99, 1.0].map(|part| format!("{:>8.1}", at(sorted, part)));
    let (share, core) = (share * 100.0, core * 100.0);
    println!("{name:<28}{}{share:>8.1}%{core:>9.1}%", times.concat());
}

/// The value `share` of all are at or below.
fn at(sorted: &[f64], share: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * share).round() as usize]
}

fn ms(from: Instant) -> f64 {
    from.elapsed().as_secs_f64() * 1e3
}

/// Processor time this process has used.
fn processor() -> Duration {
    let [mut begun, mut ended, mut system, mut own] = [FILETIME::default(); 4];
    // SAFETY: this process's own handle, which needs no closing, and places for four times.
    let said = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut begun,
            &mut ended,
            &mut system,
            &mut own,
        )
    };
    said.expect("this process's own times");
    let long = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Duration::from_nanos((long(system) + long(own)) * 100)
}

/// What the numbers were measured on: nothing in it says whose computer it is.
fn computer() -> String {
    let key = r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let said = Command::new("reg")
        .args(["query", key, "/v", "ProcessorNameString"])
        .output();
    let said = said.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    let said = said.unwrap_or_default();
    let name = said.split("REG_SZ").nth(1).unwrap_or("unknown").trim();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let build = win_build::number().unwrap_or(0);
    let how = if cfg!(debug_assertions) {
        "UNOPTIMISED, so its numbers say nothing"
    } else {
        "release"
    };
    format!(
        "{name}, {threads} threads, Windows build {build}, {how}\n{}",
        power()
    )
}

fn power() -> String {
    let mut now = SYSTEM_POWER_STATUS::default();
    // SAFETY: a place for the answer, only written during the call.
    let said = unsafe { GetSystemPowerStatus(&mut now) };
    let battery = match now.BatteryLifePercent {
        percent @ 0..=100 => format!("battery at {percent}%"),
        _ => "no battery".into(),
    };
    let saving = if now.SystemStatusFlag == 1 {
        ", energy saver on"
    } else {
        ""
    };
    match (said, now.ACLineStatus) {
        (Ok(()), 0) => format!("on battery, {battery}{saving}"),
        (Ok(()), 1) => format!("plugged in, {battery}{saving}"),
        _ => "plugged in or not: unknown".into(),
    }
}
