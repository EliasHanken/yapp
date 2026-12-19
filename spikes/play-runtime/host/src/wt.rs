//! Wasmtime: games are components, as ADR-0019 plans. Native code through Cranelift, or
//! Cranelift's bytecode for the Pulley interpreter (`Options::pulley`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wasmtime::component::{Component, Linker, TypedFunc};
use wasmtime::{Config, Engine, Store, StoreContextMut, StoreLimits, StoreLimitsBuilder, Trap};

use crate::common::{
    Draws, EPOCH_TICK_MS, FRAME_BUDGET_TICKS, FUEL_FOR_A_RUNAWAY, FUEL_PER_FRAME, LoadTimes,
    MEMORY_LIMIT, Metering, Options, Sprite, Stop, ms_since, text,
};

#[cfg(feature = "wasmtime-parallel")]
pub const ENGINE: &str = "wasmtime-parallel";
#[cfg(all(feature = "wasmtime-native", not(feature = "wasmtime-parallel")))]
pub const ENGINE: &str = "wasmtime-native";
#[cfg(all(feature = "wasmtime-pulley", not(feature = "wasmtime-native")))]
pub const ENGINE: &str = "wasmtime-pulley";
#[cfg(not(any(feature = "wasmtime-native", feature = "wasmtime-pulley")))]
pub const ENGINE: &str = "wasmtime-precompiled";

/// Whether this build can run Pulley bytecode.
const HAS_PULLEY: bool = cfg!(any(
    feature = "wasmtime-pulley",
    feature = "wasmtime-precompiled"
));
/// Whether this build can compile WebAssembly itself.
const HAS_COMPILER: bool = cfg!(any(
    feature = "wasmtime-native",
    feature = "wasmtime-pulley"
));

/// The configurations this build measures.
pub fn variants() -> Vec<Options> {
    let option = |pulley, metering, nan_canonical| Options {
        pulley,
        metering,
        nan_canonical,
    };
    if !HAS_COMPILER {
        // Only what `precompile` wrote: Pulley bytecode with an epoch deadline.
        return vec![option(true, Metering::Epoch, false)];
    }
    let mut all = Vec::new();
    if cfg!(feature = "wasmtime-native") {
        all.extend([
            option(false, Metering::None, false),
            option(false, Metering::Epoch, false),
            option(false, Metering::Fuel, false),
            option(false, Metering::Fuel, true),
        ]);
    }
    if HAS_PULLEY {
        all.extend([
            option(true, Metering::None, false),
            option(true, Metering::Epoch, false),
            option(true, Metering::Fuel, false),
        ]);
    }
    all
}

/// The configuration a windowed game runs with.
pub fn default_options() -> Options {
    Options {
        pulley: !cfg!(feature = "wasmtime-native"),
        metering: Metering::Epoch,
        nan_canonical: false,
    }
}

/// A sprite as the component model hands it over: x, y, w, h, colour.
type SpriteTuple = (f32, f32, f32, f32, u32);

pub struct Host {
    pub draws: Draws,
    limits: StoreLimits,
}

/// Advances an engine's epoch clock once a millisecond, until dropped.
struct Ticker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Ticker {
    fn start(engine: &Engine) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (engine, stopped) = (engine.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(EPOCH_TICK_MS));
                engine.increment_epoch();
            }
        });
        Ticker {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn engine(options: &Options) -> Result<Engine, String> {
    let mut config = Config::new();
    config.epoch_interruption(options.metering == Metering::Epoch);
    config.consume_fuel(options.metering == Metering::Fuel);
    #[cfg(any(feature = "wasmtime-native", feature = "wasmtime-pulley"))]
    config.cranelift_nan_canonicalization(options.nan_canonical);
    if options.pulley {
        if !HAS_PULLEY {
            return Err("this build has no Pulley interpreter".into());
        }
        config.target("pulley64").map_err(text)?;
    }
    Engine::new(&config).map_err(text)
}

/// Where `precompile` writes and a compiler-less build reads.
///
/// The folder has to be named, and absolutely: what is read from it is trusted like
/// native code, so it must not depend on where the process happens to be started.
fn precompiled(name: &str) -> Result<std::path::PathBuf, String> {
    let dir = std::env::var_os("YAPP_PLAY_PRECOMPILED")
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .ok_or("set YAPP_PLAY_PRECOMPILED to an absolute folder")?;
    Ok(dir.join(format!("{name}.cwasm")))
}

/// The game `name`, read from disk and compiled.
#[cfg(any(feature = "wasmtime-native", feature = "wasmtime-pulley"))]
fn component(engine: &Engine, name: &str) -> Result<Component, String> {
    Component::new(engine, play_spike_guests::load(name, "component")?).map_err(text)
}

#[cfg(not(any(feature = "wasmtime-native", feature = "wasmtime-pulley")))]
fn component(engine: &Engine, name: &str) -> Result<Component, String> {
    // SAFETY: the file is what this spike's own `precompile` wrote a moment ago. Wasmtime
    // does not check a precompiled file: whoever wrote it is trusted like native code,
    // which is why this is no way to load a stranger's game.
    unsafe { Component::deserialize_file(engine, precompiled(name)?) }.map_err(text)
}

/// Compile every test game for the Pulley interpreter, for a build without a compiler.
#[cfg(any(feature = "wasmtime-native", feature = "wasmtime-pulley"))]
pub fn precompile() -> Result<(), String> {
    let engine = engine(&Options {
        pulley: true,
        metering: Metering::Epoch,
        nan_canonical: false,
    })?;
    for name in [
        "game",
        "spin",
        "grow",
        "big-memory",
        "recurse",
        "bad-import",
        "big",
    ] {
        let bytes = play_spike_guests::load(name, "component")?;
        let path = precompiled(name)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(text)?;
        }
        let compiled = engine.precompile_component(&bytes).map_err(text)?;
        std::fs::write(&path, &compiled).map_err(text)?;
        println!(
            "{} {} bytes of WebAssembly -> {} bytes",
            path.display(),
            bytes.len(),
            compiled.len()
        );
    }
    Ok(())
}

#[cfg(not(any(feature = "wasmtime-native", feature = "wasmtime-pulley")))]
pub fn precompile() -> Result<(), String> {
    Err("this build has no compiler".into())
}

fn store(engine: &Engine, options: &Options) -> Store<Host> {
    let limits = StoreLimitsBuilder::new()
        .memory_size(MEMORY_LIMIT)
        .memories(4)
        .tables(8)
        .instances(8)
        .trap_on_grow_failure(true)
        .build();
    let mut store = Store::new(
        engine,
        Host {
            draws: Draws::default(),
            limits,
        },
    );
    store.limiter(|host| &mut host.limits);
    arm(&mut store, options, FRAME_BUDGET_TICKS, FUEL_PER_FRAME);
    store
}

/// Give the game its budget for the next call: `ticks` of the epoch clock, or `fuel`.
fn arm(store: &mut Store<Host>, options: &Options, ticks: u64, fuel: u64) {
    match options.metering {
        Metering::None => {}
        Metering::Epoch => store.set_epoch_deadline(ticks),
        Metering::Fuel => store.set_fuel(fuel).expect("fuel is on"),
    }
}

/// Everything a game may call: two ways to draw, nothing else.
fn linker(engine: &Engine) -> Result<Linker<Host>, String> {
    let mut linker = Linker::new(engine);
    let mut root = linker.root();
    root.func_wrap(
        "draw",
        |mut cx: StoreContextMut<'_, Host>, (x, y, w, h, colour): (f32, f32, f32, f32, u32)| {
            let draws = &mut cx.data_mut().draws;
            draws.calls += 1;
            draws.sprites.push(Sprite { x, y, w, h, colour });
            Ok(())
        },
    )
    .map_err(text)?;
    root.func_wrap(
        "draw-list",
        |mut cx: StoreContextMut<'_, Host>, (sprites,): (Vec<SpriteTuple>,)| {
            let draws = &mut cx.data_mut().draws;
            draws.calls += 1;
            draws
                .sprites
                .extend(sprites.into_iter().map(|(x, y, w, h, colour)| Sprite {
                    x,
                    y,
                    w,
                    h,
                    colour,
                }));
            Ok(())
        },
    )
    .map_err(text)?;
    Ok(linker)
}

pub struct Game {
    store: Store<Host>,
    options: Options,
    init: TypedFunc<(u32,), ()>,
    frame: TypedFunc<(f32, u32), (u32,)>,
    life_init: TypedFunc<(), ()>,
    life_step: TypedFunc<(), (u32,)>,
    /// How long one call may run, in epoch ticks.
    budget_ticks: u64,
    _ticker: Option<Ticker>,
}

impl Game {
    pub fn load(options: &Options) -> Result<(Game, LoadTimes), String> {
        let mut times = LoadTimes::default();
        let start = Instant::now();
        let engine = engine(options)?;
        let ticker = (options.metering == Metering::Epoch).then(|| Ticker::start(&engine));
        let linker = linker(&engine)?;
        times.engine_ms = ms_since(start);

        let start = Instant::now();
        let component = component(&engine, "game")?;
        times.compile_ms = ms_since(start);

        let start = Instant::now();
        let mut store = store(&engine, options);
        let instance = linker.instantiate(&mut store, &component).map_err(text)?;
        let init = instance.get_typed_func(&mut store, "init").map_err(text)?;
        let frame = instance.get_typed_func(&mut store, "frame").map_err(text)?;
        let life_init = instance
            .get_typed_func(&mut store, "life-init")
            .map_err(text)?;
        let life_step = instance
            .get_typed_func(&mut store, "life-step")
            .map_err(text)?;
        times.instantiate_ms = ms_since(start);
        let budget_ticks = FRAME_BUDGET_TICKS;
        Ok((
            Game {
                store,
                options: *options,
                init,
                frame,
                life_init,
                life_step,
                budget_ticks,
                _ticker: ticker,
            },
            times,
        ))
    }

    /// For timing a step that is meant to be slow: a deadline far beyond a frame's.
    pub fn relax_budget(&mut self) {
        self.budget_ticks = 600_000;
    }

    pub fn init(&mut self, count: u32) -> Result<(), String> {
        arm(
            &mut self.store,
            &self.options,
            self.budget_ticks,
            FUEL_PER_FRAME,
        );
        self.init.call(&mut self.store, (count,)).map_err(text)
    }

    /// One frame; what it drew is in [`Game::draws`].
    pub fn frame(&mut self, dt: f32, mode: u32) -> Result<u32, String> {
        let draws = &mut self.store.data_mut().draws;
        draws.sprites.clear();
        draws.calls = 0;
        arm(
            &mut self.store,
            &self.options,
            self.budget_ticks,
            FUEL_PER_FRAME,
        );
        self.frame
            .call(&mut self.store, (dt, mode))
            .map(|(n,)| n)
            .map_err(text)
    }

    pub fn life_init(&mut self) -> Result<(), String> {
        arm(
            &mut self.store,
            &self.options,
            self.budget_ticks,
            FUEL_PER_FRAME,
        );
        self.life_init.call(&mut self.store, ()).map_err(text)
    }

    pub fn life_step(&mut self) -> Result<u32, String> {
        arm(
            &mut self.store,
            &self.options,
            self.budget_ticks,
            FUEL_PER_FRAME,
        );
        self.life_step
            .call(&mut self.store, ())
            .map(|(n,)| n)
            .map_err(text)
    }

    pub fn draws(&self) -> &Draws {
        &self.store.data().draws
    }
}

/// How long the 1 MiB stand-in game takes to load, and to run for the first time.
pub fn load_big(options: &Options) -> Result<(f64, f64), String> {
    let engine = engine(options)?;
    let _ticker = (options.metering == Metering::Epoch).then(|| Ticker::start(&engine));
    let start = Instant::now();
    let component = component(&engine, "big")?;
    let compile_ms = ms_since(start);
    let start = Instant::now();
    let mut store = store(&engine, options);
    let instance = Linker::new(&engine)
        .instantiate(&mut store, &component)
        .map_err(text)?;
    let run: TypedFunc<(), ()> = instance.get_typed_func(&mut store, "run").map_err(text)?;
    run.call(&mut store, ()).map_err(text)?;
    Ok((compile_ms, ms_since(start)))
}

/// Run each misbehaving game and report how it was stopped.
pub fn sandbox(pulley: bool) -> Vec<Stop> {
    let epoch = Options {
        pulley,
        metering: Metering::Epoch,
        nan_canonical: false,
    };
    let fuel = Options {
        metering: Metering::Fuel,
        ..epoch
    };
    let mut stops = vec![
        misbehave("loops for ever (16 ms epoch deadline)", "spin", &epoch),
        misbehave("allocates for ever (64 MiB limit)", "grow", &epoch),
        misbehave("starts with 1 GiB of memory", "big-memory", &epoch),
        misbehave("recurses for ever", "recurse", &epoch),
        misbehave("imports what the host doesn't offer", "bad-import", &epoch),
    ];
    if HAS_COMPILER {
        stops.insert(1, misbehave("loops for ever (100 M fuel)", "spin", &fuel));
    }
    // The process and the engine are fine afterwards: a well-behaved game still runs.
    let start = Instant::now();
    let after = Game::load(&epoch).and_then(|(mut game, _)| {
        game.init(100)?;
        game.frame(1.0 / 60.0, 1)
    });
    stops.push(Stop {
        test: "a well-behaved game still runs afterwards",
        stopped: after == Ok(100),
        stage: "run",
        ms: ms_since(start),
        detail: format!("{after:?}"),
    });
    stops
}

fn misbehave(test: &'static str, name: &str, options: &Options) -> Stop {
    let stop = |stopped, stage, start: Instant, detail: String| Stop {
        test,
        stopped,
        stage,
        ms: ms_since(start),
        detail,
    };
    let start = Instant::now();
    let engine = match engine(options) {
        Ok(engine) => engine,
        Err(e) => return stop(false, "load", start, e),
    };
    let _ticker = (options.metering == Metering::Epoch).then(|| Ticker::start(&engine));
    let component = match component(&engine, name) {
        Ok(component) => component,
        Err(e) => return stop(false, "load", start, first_line(&e)),
    };
    // The clock starts here: compiling is not part of how long a stop takes.
    let start = Instant::now();
    let mut store = store(&engine, options);
    arm(&mut store, options, FRAME_BUDGET_TICKS, FUEL_FOR_A_RUNAWAY);
    let instance = match Linker::new(&engine).instantiate(&mut store, &component) {
        Ok(instance) => instance,
        Err(e) => return stop(true, "instantiate", start, describe(&e)),
    };
    let run: TypedFunc<(), ()> = match instance.get_typed_func(&mut store, "run") {
        Ok(run) => run,
        Err(e) => return stop(false, "instantiate", start, describe(&e)),
    };
    match run.call(&mut store, ()) {
        Ok(()) => stop(false, "run", start, "it returned".into()),
        Err(e) => stop(true, "run", start, describe(&e)),
    }
}

/// The trap, if the error is one, else its innermost cause.
fn describe(error: &wasmtime::Error) -> String {
    match error.downcast_ref::<Trap>() {
        Some(trap) => format!("trap: {trap}"),
        None => first_line(&error.root_cause().to_string()),
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_string()
}
