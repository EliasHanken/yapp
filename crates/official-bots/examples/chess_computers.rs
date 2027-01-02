//! Two of the five computers play each other with a real engine, for trying an engine out:
//! each move, and how long the slowest took.
//!
//! ```sh
//! cargo run -q -p yapp-official-bots --example chess_computers -- path/to/patricia
//! ```

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use yapp_official_bots::chess::{Computer, Engines};

/// Half moves. Nobody judges a draw here.
const MOST: usize = 200;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let engine = std::env::args_os().nth(1).map(PathBuf::from);
    let engines = Engines::new(Some(engine.context("the engine's file, please")?));
    for pair in Computer::ALL.windows(2) {
        let sit = |who| engines.sit(who).map_err(|why| anyhow!("{why:?}"));
        let mut two = [sit(pair[0])?, sit(pair[1])?];
        let (mut played, mut slowest) = (Vec::new(), Duration::ZERO);
        while played.len() < MOST {
            let begun = Instant::now();
            // No move is the end of the game here.
            let Ok(mv) = two[played.len() % 2].answer(&played).await else {
                break;
            };
            slowest = slowest.max(begun.elapsed());
            played.push(mv);
        }
        let all: Vec<String> = played.iter().map(ToString::to_string).collect();
        println!(
            "{} plays {}: {}",
            pair[0].name(),
            pair[1].name(),
            all.join(" ")
        );
        println!("  {} half moves, the slowest in {slowest:.1?}", all.len());
    }
    Ok(())
}
