//! Time local search over a fixture cache (what the search box asks the cache for):
//!
//!   cargo run --release -p yapp-fixtures --example search_probe -- <fixture.sqlite3>
//!
//! Each query runs 5 times to warm up, then 50 times; it prints the median and p95 in
//! ms. Opening migrates the file to the current cache schema: use a copy if the
//! original must stay as it is.

use std::time::Instant;

use yapp_client_core::cache::Cache;

/// Words of the fixture's vocabulary, a phrase, a CJK fragment and a miss.
const QUERIES: &[&str] = &["latency", "release notes", "rollback", "テスト", "zzzz"];
/// Hits the desktop's search box shows (`search.rs`).
const LIMIT: usize = 20;
const WARMUP: usize = 5;
const RUNS: usize = 50;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: search_probe <fixture.sqlite3>")?;
    let cache = Cache::open(std::path::Path::new(&path))?;
    println!("| query | hits | p50 ms | p95 ms |");
    println!("|---|---|---|---|");
    for q in QUERIES {
        let mut times = Vec::with_capacity(RUNS);
        let mut hits = 0;
        for i in 0..WARMUP + RUNS {
            let t = Instant::now();
            hits = cache.search(q, LIMIT)?.len();
            if i >= WARMUP {
                times.push(t.elapsed().as_secs_f64() * 1000.0);
            }
        }
        times.sort_by(f64::total_cmp);
        let rank = |p: f64| times[(((p / 100.0) * RUNS as f64).ceil() as usize).clamp(1, RUNS) - 1];
        println!("| {q} | {hits} | {:.3} | {:.3} |", rank(50.0), rank(95.0));
    }
    Ok(())
}
