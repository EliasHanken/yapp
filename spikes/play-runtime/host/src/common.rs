//! What every engine build shares: the draw list, the limits, and how results are
//! measured and written.

use std::fmt::Write as _;

/// The most memory a game gets.
pub const MEMORY_LIMIT: usize = 64 << 20;
/// How long one frame of a game may run before it is stopped, in ticks of
/// [`EPOCH_TICK_MS`]. (wasmi has no such clock.)
#[cfg_attr(feature = "wasmi", allow(dead_code))]
pub const FRAME_BUDGET_TICKS: u64 = 16;
/// How often the epoch clock advances.
#[cfg_attr(feature = "wasmi", allow(dead_code))]
pub const EPOCH_TICK_MS: u64 = 1;
/// Fuel for one frame when fuel is the meter: far more than the test games use.
pub const FUEL_PER_FRAME: u64 = 1_000_000_000;
/// Fuel for the game that loops for ever, when fuel is what stops it.
pub const FUEL_FOR_A_RUNAWAY: u64 = 100_000_000;

/// One sprite of a draw list, laid out as the game writes it (20 bytes).
#[derive(Clone, Copy, Default, Debug)]
#[cfg_attr(feature = "window", derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct Sprite {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub colour: u32,
}

/// What a game drew this frame.
#[derive(Default)]
pub struct Draws {
    pub sprites: Vec<Sprite>,
    /// Calls from the game into the host this frame.
    pub calls: u64,
}

/// How a game's running time is bounded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Metering {
    None,
    /// A deadline on a clock another thread advances (Wasmtime only).
    Epoch,
    /// A count of work done, the same for the same inputs.
    Fuel,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Run in Wasmtime's Pulley interpreter instead of native code.
    pub pulley: bool,
    pub metering: Metering,
    /// Make every NaN the same bits, as a sim that must replay identically needs.
    pub nan_canonical: bool,
}

impl Options {
    pub fn name(&self, engine: &str) -> String {
        let mut name = String::from(engine);
        if self.pulley {
            name.push_str("+pulley");
        }
        match self.metering {
            Metering::None => name.push_str(" unmetered"),
            Metering::Epoch => name.push_str(" epoch"),
            Metering::Fuel => name.push_str(" fuel"),
        }
        if self.nan_canonical {
            name.push_str(" nan-canonical");
        }
        name
    }
}

/// How long a game took to become ready, in milliseconds.
#[derive(Clone, Copy, Default, Debug)]
pub struct LoadTimes {
    pub engine_ms: f64,
    pub compile_ms: f64,
    pub instantiate_ms: f64,
}

/// What happened to a game that misbehaved.
pub struct Stop {
    pub test: &'static str,
    pub stopped: bool,
    /// Where it was stopped: `load`, `instantiate` or `run`.
    pub stage: &'static str,
    pub ms: f64,
    pub detail: String,
}

pub fn ms_since(start: std::time::Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

pub fn text(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

pub struct Stats {
    pub n: usize,
    pub min: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub mean: f64,
}

/// Nearest-rank percentiles of `samples`.
pub fn stats(samples: &[f64]) -> Stats {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = |p: f64| {
        if sorted.is_empty() {
            return 0.0;
        }
        let index = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len()) - 1;
        sorted[index]
    };
    Stats {
        n: sorted.len(),
        min: sorted.first().copied().unwrap_or(0.0),
        p50: rank(0.50),
        p95: rank(0.95),
        p99: rank(0.99),
        max: sorted.last().copied().unwrap_or(0.0),
        mean: if sorted.is_empty() {
            0.0
        } else {
            sorted.iter().sum::<f64>() / sorted.len() as f64
        },
    }
}

/// One line of JSON, built field by field: the measured binary carries no JSON crate.
#[derive(Default)]
pub struct Json(String);

impl Json {
    pub fn new(kind: &str) -> Self {
        Json::default().str("kind", kind)
    }

    fn key(&mut self, key: &str) {
        self.0.push(if self.0.is_empty() { '{' } else { ',' });
        let _ = write!(self.0, "\"{key}\":");
    }

    pub fn str(mut self, key: &str, value: &str) -> Self {
        self.key(key);
        self.0.push('"');
        for c in value.chars() {
            match c {
                '"' => self.0.push_str("\\\""),
                '\\' => self.0.push_str("\\\\"),
                '\n' => self.0.push_str("\\n"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(self.0, "\\u{:04x}", c as u32);
                }
                c => self.0.push(c),
            }
        }
        self.0.push('"');
        self
    }

    pub fn num(mut self, key: &str, value: f64) -> Self {
        self.key(key);
        if value.is_finite() {
            let _ = write!(self.0, "{}", (value * 10_000.0).round() / 10_000.0);
        } else {
            self.0.push_str("null");
        }
        self
    }

    pub fn int(mut self, key: &str, value: u64) -> Self {
        self.key(key);
        let _ = write!(self.0, "{value}");
        self
    }

    pub fn bool(mut self, key: &str, value: bool) -> Self {
        self.key(key);
        let _ = write!(self.0, "{value}");
        self
    }

    /// `prefix_p50`, `prefix_p95` and so on.
    pub fn stats(self, prefix: &str, s: &Stats) -> Self {
        self.int(&format!("{prefix}_n"), s.n as u64)
            .num(&format!("{prefix}_min"), s.min)
            .num(&format!("{prefix}_p50"), s.p50)
            .num(&format!("{prefix}_p95"), s.p95)
            .num(&format!("{prefix}_p99"), s.p99)
            .num(&format!("{prefix}_max"), s.max)
            .num(&format!("{prefix}_mean"), s.mean)
    }

    pub fn into_string(mut self) -> String {
        self.0.push('}');
        self.0
    }

    pub fn print(self) {
        println!("{}", self.into_string());
    }
}

/// The value after `name` on the command line.
pub fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
    }
    None
}

pub fn flag(name: &str) -> bool {
    std::env::args().skip(1).any(|a| a == name)
}

pub fn number<T: std::str::FromStr>(name: &str, default: T) -> T {
    arg(name).and_then(|v| v.parse().ok()).unwrap_or(default)
}
