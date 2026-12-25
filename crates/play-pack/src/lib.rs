//! Builds a Play box game written in Rust: each half as WebAssembly, then a component, then
//! both and the game's note as one file.
//!
//! A game is a crate with the features `rules` and `screen`, a `cdylib`, and a
//! `yapp-game.toml` beside its `Cargo.toml` (see `games/pong`).

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, ensure};
use wit_component::ComponentEncoder;
use yapp_box_game::package;
use yapp_box_game::pieces::{Game, NOTE, RULES, RULES_HALF, SCREEN_HALF};

const TARGET: &str = "wasm32-unknown-unknown";

/// The game in the crate at `folder`, as one file.
pub fn pack(folder: &Path) -> anyhow::Result<Vec<u8>> {
    let made = tempfile::tempdir()?;
    let note = folder.join(NOTE);
    std::fs::copy(&note, made.path().join(NOTE))
        .with_context(|| format!("reading {}", note.display()))?;
    for (feature, name) in [("rules", RULES_HALF), ("screen", SCREEN_HALF)] {
        std::fs::write(made.path().join(name), half(folder, feature)?)?;
    }
    let packed = package::pack(made.path(), &RULES)?;
    // What YAPP would say of it is better said here.
    Game::read(&package::Package::read(packed.bytes.clone(), &RULES)?)?;
    Ok(packed.bytes)
}

/// One half of the game in the crate at `folder`, as a component.
pub fn half(folder: &Path, feature: &str) -> anyhow::Result<Vec<u8>> {
    let module = built(folder, feature)?;
    let module = std::fs::read(&module).with_context(|| module.display().to_string())?;
    let mut encoder = ComponentEncoder::default().validate(true).module(&module)?;
    encoder.encode().context("making a component of it")
}

/// Let cargo build it, and return the file it made.
fn built(folder: &Path, feature: &str) -> anyhow::Result<PathBuf> {
    // A folder of its own: the build this may be a part of holds the usual one.
    let target = workspace(folder)?.join("target/games").join(feature);
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .current_dir(folder)
        .args(["build", "--lib", "--profile", "game", "--target", TARGET])
        .args(["--features", feature, "--target-dir"])
        .arg(&target)
        // Meant for the computer this runs on.
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS");
    ensure!(command.status()?.success(), "building {feature} failed");
    let named = std::fs::read_to_string(folder.join("Cargo.toml"))?;
    let name = named
        .lines()
        .find_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        .context("the game's Cargo.toml has no name")?
        .replace('-', "_");
    Ok(target
        .join(TARGET)
        .join("game")
        .join(format!("{name}.wasm")))
}

/// The folder of the workspace `folder` is in: the one with a `Cargo.lock`.
fn workspace(folder: &Path) -> anyhow::Result<PathBuf> {
    let folder = std::path::absolute(folder)?;
    let top = folder.ancestors().find(|f| f.join("Cargo.lock").is_file());
    Ok(top.unwrap_or(&folder).to_path_buf())
}
