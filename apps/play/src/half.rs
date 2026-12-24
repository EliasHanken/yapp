//! The first wall: one half of a game in Wasmtime, with its limits.

use std::fmt::Display;

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, ResourceLimiter, Store, Trap};
use yapp_box_game::link::{End, MAX_LOG_CHARS, MAX_LOG_LINES};

/// The two worlds of `wit/play.wit`, as Rust.
pub mod rules {
    wasmtime::component::bindgen!({ path: "../../crates/box-game/wit", world: "rules" });
}
pub mod screen {
    wasmtime::component::bindgen!({ path: "../../crates/box-game/wit", world: "screen" });
}

const MIB: usize = 1024 * 1024;
const RULES_MEMORY: usize = 32 * MIB;
const SCREEN_MEMORY: usize = 64 * MIB;
/// The most that comes out of a game with one call. Without it a small game could hand over
/// the same long text a thousand times.
const RULES_GIVE: usize = 256 * 1024;
const SCREEN_GIVE: usize = MIB;
/// The most entries in a table: what a game jumps through.
const MAX_ENTRIES: usize = 20_000;

/// Fuel is about one for each instruction: the same game uses the same on every computer.
/// Rules may use up to a full tank at once, and what is added at each step over time.
const TANK: u64 = 10_000_000;
const EACH_STEP: u64 = 2_000_000;
const TO_START: u64 = 100_000_000;

/// Why a game can't go on, and a line about it for whoever made it.
#[derive(Debug)]
pub struct Fault {
    pub end: End,
    pub why: String,
}

impl Fault {
    pub fn new(end: End, why: impl Display) -> Fault {
        let why = why.to_string();
        Fault { end, why }
    }
}

/// What a half has outside its own memory.
pub struct Outside {
    memory: usize,
    /// It asked for more memory than that. It's told no, and seldom survives it.
    full: bool,
    log: Vec<String>,
}

impl Outside {
    fn log(&mut self, line: String) {
        if self.log.len() < MAX_LOG_LINES {
            let plain = |c: char| if c.is_control() { ' ' } else { c };
            let line = line.chars().take(MAX_LOG_CHARS).map(plain).collect();
            self.log.push(line);
        }
    }
}

impl rules::RulesImports for Outside {
    fn log(&mut self, line: String) {
        self.log(line);
    }
}
impl rules::yapp::play::types::Host for Outside {}
impl screen::ScreenImports for Outside {
    fn log(&mut self, line: String) {
        self.log(line);
    }
}
impl screen::yapp::play::types::Host for Outside {}

impl ResourceLimiter for Outside {
    fn memory_growing(
        &mut self,
        _now: usize,
        wanted: usize,
        _most: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let fine = wanted <= self.memory;
        self.full |= !fine;
        Ok(fine)
    }

    fn table_growing(
        &mut self,
        _now: usize,
        wanted: usize,
        _most: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(wanted <= MAX_ENTRIES)
    }

    // One memory is the game's own. The rest is what a component adds around it.
    fn memories(&self) -> usize {
        1
    }

    fn tables(&self) -> usize {
        4
    }

    fn instances(&self) -> usize {
        8
    }
}

/// How the halves run: `counted` with fuel, and the same everywhere to the last bit.
fn engine(counted: bool) -> wasmtime::Result<Engine> {
    let mut config = Config::new();
    // A game needs none of these, and what isn't there has no mistakes in it.
    config
        .wasm_memory64(false)
        .wasm_multi_memory(false)
        .wasm_relaxed_simd(false)
        .wasm_tail_call(false)
        .concurrency_support(false);
    config
        .consume_fuel(counted)
        .cranelift_nan_canonicalization(counted);
    Engine::new(&config)
}

/// Compile it: the part that takes long.
fn compile(engine: &Engine, bytes: &[u8]) -> Result<Component, Fault> {
    // `Component::new` would also take text and, from a file, code that is compiled already.
    Component::from_binary(engine, bytes).map_err(|e| Fault::new(End::NotAGame, format!("{e:#}")))
}

fn store(engine: &Engine, memory: usize, give: usize) -> Store<Outside> {
    let outside = Outside {
        memory,
        full: false,
        log: Vec::new(),
    };
    let mut store = Store::new(engine, outside);
    store.limiter(|outside| outside);
    store.set_hostcall_fuel(give);
    store
}

/// What a call into a game gave, or why it gave nothing.
fn done<T>(store: &mut Store<Outside>, gave: wasmtime::Result<T>) -> Result<T, Fault> {
    gave.map_err(|e| {
        let end = match e.downcast_ref::<Trap>() {
            Some(Trap::OutOfFuel) => End::TooMuch,
            _ if store.data().full => End::TooBig,
            _ => End::Broke,
        };
        let said = std::mem::take(&mut store.data_mut().log);
        let why = [said, vec![format!("{e:#}")]].concat().join("\n");
        Fault::new(end, why)
    })
}

/// The half that decides.
pub struct Rules {
    store: Store<Outside>,
    half: rules::Rules,
    fuel: u64,
}

impl Rules {
    pub fn start(bytes: &[u8], seed: u64) -> Result<Rules, Fault> {
        let wrong = |e| Fault::new(End::NotAGame, format!("its rules: {e:#}"));
        let engine = engine(true).map_err(wrong)?;
        let component = compile(&engine, bytes)?;
        let mut linker = Linker::new(&engine);
        rules::Rules::add_to_linker::<_, HasSelf<_>>(&mut linker, |o| o).map_err(wrong)?;
        let mut store = store(&engine, RULES_MEMORY, RULES_GIVE);
        store.set_fuel(TO_START).map_err(wrong)?;
        let half = rules::Rules::instantiate(&mut store, &component, &linker).map_err(wrong)?;
        let started = half.call_start(&mut store, seed);
        done(&mut store, started)?;
        Ok(Rules {
            store,
            half,
            fuel: TANK,
        })
    }

    pub fn step(&mut self, now: u64, what: &[rules::Event]) -> Result<Vec<rules::Order>, Fault> {
        let broke = |e: wasmtime::Error| Fault::new(End::Broke, e);
        self.store.set_fuel(self.fuel).map_err(broke)?;
        let orders = self.half.call_step(&mut self.store, now, what);
        let orders = done(&mut self.store, orders)?;
        let left = self.store.get_fuel().map_err(broke)?;
        self.fuel = (left + EACH_STEP).min(TANK);
        Ok(orders)
    }

    /// What it wrote for its maker since the last time.
    pub fn log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.store.data_mut().log)
    }
}

/// The half that draws. Its time is counted by the clock, in [`crate::guard`]: fuel would
/// cost it speed.
pub struct Screen {
    store: Store<Outside>,
    half: screen::Screen,
}

impl Screen {
    pub fn start(bytes: &[u8], seed: u64) -> Result<Screen, Fault> {
        let wrong = |e| Fault::new(End::NotAGame, format!("its screen: {e:#}"));
        let engine = engine(false).map_err(wrong)?;
        let component = compile(&engine, bytes)?;
        let mut linker = Linker::new(&engine);
        screen::Screen::add_to_linker::<_, HasSelf<_>>(&mut linker, |o| o).map_err(wrong)?;
        let mut store = store(&engine, SCREEN_MEMORY, SCREEN_GIVE);
        let half = screen::Screen::instantiate(&mut store, &component, &linker).map_err(wrong)?;
        let started = half.call_start(&mut store, seed);
        done(&mut store, started)?;
        Ok(Screen { store, half })
    }

    pub fn frame(&mut self, now: u64, what: &[screen::Event]) -> Result<screen::Picture, Fault> {
        let picture = self.half.call_frame(&mut self.store, now, what);
        done(&mut self.store, picture)
    }

    /// What it wrote for its maker since the last time.
    pub fn log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.store.data_mut().log)
    }
}
