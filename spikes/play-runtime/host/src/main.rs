//! A stand-in for `yapp-play` (YAPP Play slice 0): runs a game's client in one
//! WebAssembly engine, chosen at build time, and measures it.
//!
//! ```text
//! yapp-play-spike bench                  load and frame times, one JSON line per result
//! yapp-play-spike sandbox [--pulley]     misbehaving games, and how each is stopped
//! yapp-play-spike first-frame            load the game, run one frame, say how long it took
//! yapp-play-spike launch --runs 11 -- first-frame
//!                                        start this binary again and again, timing each
//! yapp-play-spike precompile             Pulley bytecode for a build without a compiler
//! yapp-play-spike drawlist               no window: each frame's draw list to stdout
//! ```
//!
//! Built with the `window` feature it also has `window` and `offscreen` (see window.rs).

mod common;
mod drawlist;
#[cfg(feature = "wasmi")]
#[path = "wi.rs"]
mod engine;
#[cfg(not(feature = "wasmi"))]
#[path = "wt.rs"]
mod engine;
#[cfg(feature = "window")]
mod window;

use std::process::{Command, ExitCode, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use common::{Json, Options, flag, ms_since, number, stats};
use engine::Game;

/// The environment variable `launch` hands its child: when it was started, in
/// nanoseconds since 1970.
pub const STARTED_AT: &str = "YAPP_PLAY_STARTED_NS";

fn main() -> ExitCode {
    let entered = now_ns();
    let result = match std::env::args().nth(1).as_deref() {
        Some("bench") => bench(),
        Some("sandbox") => sandbox(),
        Some("first-frame") => first_frame(entered),
        Some("launch") => launch(),
        Some("precompile") => engine::precompile(),
        Some("drawlist") => drawlist::run(),
        #[cfg(feature = "window")]
        Some("window") => window::run(entered, window::Target::Window),
        #[cfg(feature = "window")]
        Some("offscreen") => window::run(entered, window::Target::Offscreen),
        _ => Err("usage: yapp-play-spike bench | sandbox | first-frame | launch | precompile | drawlist | window | offscreen".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("yapp-play-spike: {error}");
            ExitCode::FAILURE
        }
    }
}

pub fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Milliseconds from when `launch` started this process to `at`; `None` when run by hand.
pub fn since_started(at: u128) -> Option<f64> {
    let started: u128 = std::env::var(STARTED_AT).ok()?.parse().ok()?;
    Some(at.saturating_sub(started) as f64 / 1e6)
}

fn bench() -> Result<(), String> {
    let quick = flag("--quick");
    for options in engine::variants() {
        let config = options.name(engine::ENGINE);

        // Loading, five times: the first is the cold one in this process.
        let mut loads = Vec::new();
        for _ in 0..5 {
            loads.push(Game::load(&options)?.1);
        }
        let column =
            |f: fn(&common::LoadTimes) -> f64| stats(&loads.iter().map(f).collect::<Vec<_>>());
        Json::new("load")
            .str("config", &config)
            .num("first_compile_ms", loads[0].compile_ms)
            .num("first_instantiate_ms", loads[0].instantiate_ms)
            .num("first_engine_ms", loads[0].engine_ms)
            .num("compile_ms_p50", column(|t| t.compile_ms).p50)
            .num("instantiate_ms_p50", column(|t| t.instantiate_ms).p50)
            .num("engine_ms_p50", column(|t| t.engine_ms).p50)
            .print();

        let (mut game, _) = Game::load(&options)?;
        // These time the engine, so nothing here should hit a frame's deadline.
        game.relax_budget();
        for (count, mode) in [(2_000u32, 0u32), (2_000, 1), (20_000, 0), (20_000, 1)] {
            let frames = if quick { 60 } else { 600 };
            sprites(&mut game, &config, count, mode, frames)?;
        }
        life(&mut game, &config, if quick { 10 } else { 100 })?;

        let mut compiles = Vec::new();
        let mut runs = Vec::new();
        for _ in 0..if quick { 1 } else { 3 } {
            let (compile_ms, run_ms) = engine::load_big(&options)?;
            compiles.push(compile_ms);
            runs.push(run_ms);
        }
        Json::new("load-1mib")
            .str("config", &config)
            .int(
                "wasm_bytes",
                play_spike_guests::load("big", "core")?.len() as u64,
            )
            .num("compile_ms_p50", stats(&compiles).p50)
            .num("instantiate_and_first_run_ms_p50", stats(&runs).p50)
            .print();
    }
    Ok(())
}

/// `frames` frames of `count` bouncing sprites, drawn one call each (`mode` 0) or as one
/// list (`mode` 1).
fn sprites(
    game: &mut Game,
    config: &str,
    count: u32,
    mode: u32,
    frames: usize,
) -> Result<(), String> {
    game.init(count)?;
    for _ in 0..30 {
        game.frame(1.0 / 60.0, mode)?;
    }
    let mut micros = Vec::with_capacity(frames);
    for _ in 0..frames {
        let start = Instant::now();
        let drawn = game.frame(1.0 / 60.0, mode)?;
        micros.push(ms_since(start) * 1000.0);
        if drawn != count || game.draws().sprites.len() != count as usize {
            return Err(format!(
                "{config}: drew {} of {count}",
                game.draws().sprites.len()
            ));
        }
    }
    Json::new("sprites")
        .str("config", config)
        .int("sprites", count.into())
        .str(
            "draw",
            if mode == 0 {
                "one call per sprite"
            } else {
                "one list"
            },
        )
        .int("host_calls_per_frame", game.draws().calls)
        .stats("frame_us", &stats(&micros))
        .print();
    Ok(())
}

/// `steps` generations of Life on a 256 x 256 grid: about 15 million instructions each.
fn life(game: &mut Game, config: &str, steps: usize) -> Result<(), String> {
    game.life_init()?;
    game.life_step()?;
    let mut millis = Vec::with_capacity(steps);
    let mut live = 0;
    for _ in 0..steps {
        let start = Instant::now();
        live = game.life_step()?;
        millis.push(ms_since(start));
    }
    Json::new("life")
        .str("config", config)
        .int("live_cells", live.into())
        .stats("step_ms", &stats(&millis))
        .print();
    Ok(())
}

fn sandbox() -> Result<(), String> {
    let pulley = flag("--pulley");
    let mut all_stopped = true;
    for stop in engine::sandbox(pulley) {
        all_stopped &= stop.stopped;
        Json::new("sandbox")
            .str("engine", engine::ENGINE)
            .bool("pulley", pulley)
            .str("test", stop.test)
            .bool("stopped", stop.stopped)
            .str("stage", stop.stage)
            .num("ms", stop.ms)
            .str("detail", &stop.detail)
            .print();
    }
    if all_stopped {
        Ok(())
    } else {
        Err("a misbehaving game was not stopped".into())
    }
}

/// Without a window: how long from process start until a game has run its first frame.
fn first_frame(entered: u128) -> Result<(), String> {
    let options = chosen_options();
    let start = Instant::now();
    let (mut game, times) = Game::load(&options)?;
    game.init(2_000)?;
    game.frame(1.0 / 60.0, 1)?;
    let in_process_ms = ms_since(start);
    let mut line = Json::new("first-frame")
        .str("config", &options.name(engine::ENGINE))
        .bool("window", false)
        .num("engine_ms", times.engine_ms)
        .num("compile_ms", times.compile_ms)
        .num("instantiate_ms", times.instantiate_ms)
        .num("main_to_first_frame_ms", in_process_ms);
    if let Some(spawn_ms) = since_started(entered) {
        line = line
            .num("spawn_to_main_ms", spawn_ms)
            .num("total_ms", spawn_ms + in_process_ms);
    }
    line.print();
    Ok(())
}

/// The windowed game's configuration, or the Pulley one with `--pulley`.
pub fn chosen_options() -> Options {
    let mut options = engine::default_options();
    if flag("--pulley") {
        options.pulley = true;
    }
    options
}

/// Start this binary `--runs` times with the arguments after `--`, and time each run from
/// just before the spawn to the child's own report of its first frame.
fn launch() -> Result<(), String> {
    let runs: usize = number("--runs", 11);
    let child_args: Vec<String> = std::env::args().skip_while(|a| a != "--").skip(1).collect();
    if child_args.is_empty() {
        return Err("launch: nothing to start after `--`".into());
    }
    let exe = std::env::current_exe().map_err(common::text)?;
    let mut totals = Vec::new();
    let mut spawns = Vec::new();
    for run in 0..runs {
        let output = Command::new(&exe)
            .args(&child_args)
            .env(STARTED_AT, now_ns().to_string())
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .map_err(common::text)?;
        let out = String::from_utf8_lossy(&output.stdout);
        let line = out
            .lines()
            .find(|l| l.contains("\"kind\":\"first-frame\""))
            .unwrap_or_default();
        let (Some(total), Some(spawn)) = (field(line, "total_ms"), field(line, "spawn_to_main_ms"))
        else {
            return Err(format!("launch: run {run} reported no first frame: {out}"));
        };
        if run == 0 {
            println!(
                "{}",
                line.replacen("\"kind\":\"first-frame\"", "\"kind\":\"first-launch\"", 1)
            );
        }
        totals.push(total);
        spawns.push(spawn);
    }
    // The first run pays for whatever the system had not seen yet; report the rest.
    let later = if totals.len() > 1 {
        &totals[1..]
    } else {
        &totals[..]
    };
    Json::new("launch")
        .str("engine", engine::ENGINE)
        .str("args", &child_args.join(" "))
        .num("first_total_ms", totals[0])
        .stats("total_ms", &stats(later))
        .num("spawn_to_main_ms_p50", stats(&spawns).p50)
        .print();
    Ok(())
}

/// The number after `"key":` in a line of this program's JSON.
fn field(line: &str, key: &str) -> Option<f64> {
    let at = line.find(&format!("\"{key}\":"))? + key.len() + 3;
    let rest = &line[at..];
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    rest[..end].parse().ok()
}
