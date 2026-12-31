//! Time the cache work of opening a cached thread, without a window, so it can run where
//! `--bench-thread` can't (a locked screen, a headless machine):
//!
//!   cargo run --release -p yapp-gpui --example thread_probe -- <fixture-v2.sqlite3>
//!
//! It opens the busiest thread of `general` (fixture v2: 5,000 replies) as
//! `Shell::open_thread` does, 220 times: open its view, build a `ListState` for it, and
//! read the newest chunk of rows, which the first frame draws. It prints medians and
//! p95s in ms over the last 200. Frames (layout, paint) are not included:
//! `--bench-thread` has them. It opens the fixture like the app does, which migrates the
//! file to the current cache schema: use a copy if the original must stay as it is.

use std::time::Instant;

use gpui::{ListAlignment, ListState, px};
use yapp_client_core::cache::{Cache, Timeline};
use yapp_domain::UserId;

const WARMUP: usize = 20;
const OPENS: usize = 220;
/// Rows the list reads at a time (`message_list.rs`).
const CHUNK: usize = 128;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: thread_probe <fixture-v2.sqlite3>")?;
    let cache = Cache::open(std::path::Path::new(&path))?;
    let general = cache
        .workspaces(UserId::new(), "probe", |_| false)?
        .into_iter()
        .flat_map(|w| w.channels)
        .find(|c| c.name == "general")
        .ok_or("the fixture has no general channel")?;
    let root = cache
        .busiest_thread(general.id)?
        .ok_or("general has no threads: build fixture spec v2")?;
    let timeline = Timeline::Thread {
        channel: general.id,
        root,
    };
    // Per open: (open the view, new ListState, newest chunk of rows, all three).
    let mut times: Vec<[f64; 4]> = Vec::new();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let mut replies = 0;
    for i in 0..OPENS {
        let start = Instant::now();
        let t = Instant::now();
        let view = cache.open_timeline(timeline)?;
        let opened = ms(t);
        let t = Instant::now();
        let list = ListState::new(view.len(), ListAlignment::Bottom, px(800.0));
        let built = ms(t);
        let t = Instant::now();
        let rows = view.rows(view.len().saturating_sub(CHUNK)..view.len())?;
        let read = ms(t);
        let total = ms(start);
        replies = view.len();
        drop((list, rows));
        if i >= WARMUP {
            times.push([opened, built, read, total]);
        }
    }
    let pick = |k: usize, p: f64| {
        let mut x: Vec<f64> = times.iter().map(|t| t[k]).collect();
        x.sort_by(f64::total_cmp);
        let rank = ((p / 100.0) * x.len() as f64).ceil() as usize;
        x[rank.clamp(1, x.len()) - 1]
    };
    println!("thread of {replies} replies, {} opens", times.len());
    println!("| ms | open view | new ListState | newest {CHUNK} rows | total |");
    println!("|---|---|---|---|---|");
    for (label, p) in [("p50", 50.0), ("p95", 95.0)] {
        println!(
            "| {label} | {:.3} | {:.3} | {:.3} | {:.3} |",
            pick(0, p),
            pick(1, p),
            pick(2, p),
            pick(3, p)
        );
    }
    Ok(())
}
