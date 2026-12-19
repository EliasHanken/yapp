//! The spike's test games (assembled by `build.rs`), read from disk like a real game
//! would be: nothing of them is inside a measured binary.
//!
//! Each exists as `<name>.core.wasm`, a core module, and `<name>.component.wasm`, the
//! same code as a component:
//!
//! - `game`: bouncing sprites and a Game of Life grid (`wat/game.wat`).
//! - `spin`: `run` never returns.
//! - `grow`: `run` asks for memory for ever.
//! - `big-memory`: starts with 1 GiB of memory.
//! - `recurse`: `run` calls itself for ever.
//! - `bad-import`: imports a WASI call or interface the host doesn't offer.
//! - `big`: about 1 MiB of generated code, to time loading a game of that size.

use std::path::PathBuf;

/// Where the games are: `YAPP_PLAY_GUESTS` if set, else where this build put them.
pub fn dir() -> PathBuf {
    std::env::var_os("YAPP_PLAY_GUESTS")
        .map_or_else(|| PathBuf::from(env!("OUT_DIR")), PathBuf::from)
}

/// The bytes of `<name>.<form>.wasm`, `form` being `core` or `component`.
pub fn load(name: &str, form: &str) -> Result<Vec<u8>, String> {
    let path = dir().join(format!("{name}.{form}.wasm"));
    std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
}
