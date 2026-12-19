//! wasmi: an interpreter with no compiler and no executable memory. It runs core modules
//! only (no component model), so the game's draw list is read straight from its memory.

use std::time::Instant;

use play_spike_guests as guests;
use wasmi::{
    Caller, CompilationMode, Config, Engine, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};

use crate::common::{
    Draws, FUEL_FOR_A_RUNAWAY, FUEL_PER_FRAME, LoadTimes, MEMORY_LIMIT, Metering, Options, Sprite,
    Stop, ms_since, text,
};

pub const ENGINE: &str = "wasmi";

/// The configurations this build measures. wasmi has no epoch clock: fuel is its meter.
pub fn variants() -> Vec<Options> {
    vec![
        Options {
            pulley: false,
            metering: Metering::None,
            nan_canonical: false,
        },
        Options {
            pulley: false,
            metering: Metering::Fuel,
            nan_canonical: false,
        },
    ]
}

/// The configuration a windowed game runs with.
pub fn default_options() -> Options {
    Options {
        pulley: false,
        metering: Metering::Fuel,
        nan_canonical: false,
    }
}

pub struct Host {
    pub draws: Draws,
    limits: StoreLimits,
}

fn engine(options: &Options, mode: CompilationMode) -> Result<Engine, String> {
    if options.pulley || options.metering == Metering::Epoch {
        return Err("wasmi has neither Pulley nor an epoch clock".into());
    }
    let mut config = Config::default();
    config.consume_fuel(options.metering == Metering::Fuel);
    config.compilation_mode(mode);
    Ok(Engine::new(&config))
}

fn store(engine: &Engine, options: &Options, fuel: u64) -> Store<Host> {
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
    arm(&mut store, options, fuel);
    store
}

fn arm(store: &mut Store<Host>, options: &Options, fuel: u64) {
    if options.metering == Metering::Fuel {
        store.set_fuel(fuel).expect("fuel is on");
    }
}

/// Everything a game may call: two ways to draw, nothing else.
fn linker(engine: &Engine) -> Result<Linker<Host>, String> {
    let mut linker = Linker::new(engine);
    linker
        .func_wrap(
            "host",
            "draw",
            |mut caller: Caller<'_, Host>, x: f32, y: f32, w: f32, h: f32, colour: u32| {
                let draws = &mut caller.data_mut().draws;
                draws.calls += 1;
                draws.sprites.push(Sprite { x, y, w, h, colour });
            },
        )
        .map_err(text)?;
    linker
        .func_wrap(
            "host",
            "draw-list",
            |mut caller: Caller<'_, Host>, at: u32, count: u32| {
                let Some(memory) = caller
                    .get_export("memory")
                    .and_then(|export| export.into_memory())
                else {
                    return;
                };
                read_draw_list(memory, &mut caller, at as usize, count as usize);
            },
        )
        .map_err(text)?;
    Ok(linker)
}

/// Copy `count` sprites out of the game's memory, checking the bounds as the canonical
/// ABI would.
fn read_draw_list(memory: Memory, caller: &mut Caller<'_, Host>, at: usize, count: usize) {
    let (bytes, host) = memory.data_and_store_mut(caller);
    let Some(list) = count
        .checked_mul(20)
        .and_then(|len| bytes.get(at..at.checked_add(len)?))
    else {
        return;
    };
    let f = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    host.draws.calls += 1;
    host.draws
        .sprites
        .extend(list.as_chunks::<20>().0.iter().map(|s| Sprite {
            x: f(&s[0..4]),
            y: f(&s[4..8]),
            w: f(&s[8..12]),
            h: f(&s[12..16]),
            colour: u32::from_le_bytes([s[16], s[17], s[18], s[19]]),
        }));
}

pub struct Game {
    store: Store<Host>,
    options: Options,
    init: TypedFunc<u32, ()>,
    frame: TypedFunc<(f32, u32), u32>,
    life_init: TypedFunc<(), ()>,
    life_step: TypedFunc<(), u32>,
}

impl Game {
    pub fn load(options: &Options) -> Result<(Game, LoadTimes), String> {
        let mut times = LoadTimes::default();
        let start = Instant::now();
        let engine = engine(options, CompilationMode::Eager)?;
        let linker = linker(&engine)?;
        times.engine_ms = ms_since(start);

        let start = Instant::now();
        let module = Module::new(&engine, guests::load("game", "core")?).map_err(text)?;
        times.compile_ms = ms_since(start);

        let start = Instant::now();
        let mut store = store(&engine, options, FUEL_PER_FRAME);
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(text)?;
        let init = instance.get_typed_func(&store, "init").map_err(text)?;
        let frame = instance.get_typed_func(&store, "frame").map_err(text)?;
        let life_init = instance.get_typed_func(&store, "life-init").map_err(text)?;
        let life_step = instance.get_typed_func(&store, "life-step").map_err(text)?;
        times.instantiate_ms = ms_since(start);
        Ok((
            Game {
                store,
                options: *options,
                init,
                frame,
                life_init,
                life_step,
            },
            times,
        ))
    }

    /// wasmi has no deadline to relax: fuel is its only budget.
    pub fn relax_budget(&mut self) {}

    pub fn init(&mut self, count: u32) -> Result<(), String> {
        arm(&mut self.store, &self.options, FUEL_PER_FRAME);
        self.init.call(&mut self.store, count).map_err(text)
    }

    /// One frame; what it drew is in [`Game::draws`].
    pub fn frame(&mut self, dt: f32, mode: u32) -> Result<u32, String> {
        let draws = &mut self.store.data_mut().draws;
        draws.sprites.clear();
        draws.calls = 0;
        arm(&mut self.store, &self.options, FUEL_PER_FRAME);
        self.frame.call(&mut self.store, (dt, mode)).map_err(text)
    }

    pub fn life_init(&mut self) -> Result<(), String> {
        arm(&mut self.store, &self.options, FUEL_PER_FRAME);
        self.life_init.call(&mut self.store, ()).map_err(text)
    }

    pub fn life_step(&mut self) -> Result<u32, String> {
        arm(&mut self.store, &self.options, FUEL_PER_FRAME);
        self.life_step.call(&mut self.store, ()).map_err(text)
    }

    pub fn draws(&self) -> &Draws {
        &self.store.data().draws
    }
}

/// How long the 1 MiB stand-in game takes to load, and to run for the first time.
/// Translated eagerly, so the load time is all of the work, as it is for a compiler.
pub fn load_big(options: &Options) -> Result<(f64, f64), String> {
    let engine = engine(options, CompilationMode::Eager)?;
    let start = Instant::now();
    let module = Module::new(&engine, guests::load("big", "core")?).map_err(text)?;
    let compile_ms = ms_since(start);
    let start = Instant::now();
    let mut store = store(&engine, options, FUEL_PER_FRAME);
    let instance = Linker::new(&engine)
        .instantiate_and_start(&mut store, &module)
        .map_err(text)?;
    let run: TypedFunc<(), ()> = instance.get_typed_func(&store, "run").map_err(text)?;
    run.call(&mut store, ()).map_err(text)?;
    Ok((compile_ms, ms_since(start)))
}

pub fn precompile() -> Result<(), String> {
    Err("wasmi has nothing to precompile".into())
}

/// Run each misbehaving game and report how it was stopped.
pub fn sandbox(_pulley: bool) -> Vec<Stop> {
    let fuel = Options {
        pulley: false,
        metering: Metering::Fuel,
        nan_canonical: false,
    };
    let mut stops = vec![
        misbehave("loops for ever (100 M fuel)", "spin", &fuel),
        misbehave("allocates for ever (64 MiB limit)", "grow", &fuel),
        misbehave("starts with 1 GiB of memory", "big-memory", &fuel),
        misbehave("recurses for ever", "recurse", &fuel),
        misbehave("imports what the host doesn't offer", "bad-import", &fuel),
    ];
    let start = Instant::now();
    let after = Game::load(&fuel).and_then(|(mut game, _)| {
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
    let engine = match engine(options, CompilationMode::Eager) {
        Ok(engine) => engine,
        Err(e) => return stop(false, "load", start, e),
    };
    let module = match guests::load(name, "core")
        .and_then(|bytes| Module::new(&engine, bytes).map_err(|e| e.to_string()))
    {
        Ok(module) => module,
        Err(e) => return stop(false, "load", start, e),
    };
    // The clock starts here: translating is not part of how long a stop takes.
    let start = Instant::now();
    let mut store = store(&engine, options, FUEL_FOR_A_RUNAWAY);
    let instance = match Linker::new(&engine).instantiate_and_start(&mut store, &module) {
        Ok(instance) => instance,
        Err(e) => return stop(true, "instantiate", start, e.to_string()),
    };
    let run: TypedFunc<(), ()> = match instance.get_typed_func(&store, "run") {
        Ok(run) => run,
        Err(e) => return stop(false, "instantiate", start, e.to_string()),
    };
    match run.call(&mut store, ()) {
        Ok(()) => stop(false, "run", start, "it returned".into()),
        Err(e) => stop(true, "run", start, e.to_string()),
    }
}
