//! Time the cache work of a channel switch per target channel, without a window, so it
//! can run where `--bench-switch` can't (a locked screen, a headless machine):
//!
//!   cargo run --release -p yapp-gpui --example switch_probe -- <fixture.sqlite3>
//!
//! It repeats `--bench-switch`'s round-robin over the first 10 non-empty channels and
//! does what `Shell::select_channel` does to the list on each switch: keep the view
//! being left, refresh the kept view of the target (or open it on a first visit), and
//! build a new `ListState` for it. It prints medians in ms over 380 switches after 20
//! warm-up switches. Frames (layout, paint) are not included: `--bench-switch` has them.
//! It opens the fixture like the app does, which migrates the file to the current
//! cache schema: use a copy if the original must stay as it is.

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use gpui::{ListAlignment, ListState, px};
use yapp_client_core::cache::{Cache, TimelineView};
use yapp_domain::{ChannelId, UserId};

const CHANNELS: usize = 10;
const WARMUP: usize = 20;
const SWITCHES: usize = 400;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: switch_probe <fixture.sqlite3>")?;
    let cache = Cache::open(std::path::Path::new(&path))?;
    let channels: Vec<(ChannelId, String)> = cache
        .workspaces(UserId::new(), "probe", |_| false)?
        .into_iter()
        .flat_map(|w| w.channels)
        .filter(|c| c.latest_seq.get() > 0)
        .take(CHANNELS)
        .map(|c| (c.id, c.name))
        .collect();
    let mut kept: HashMap<ChannelId, TimelineView> = HashMap::new();
    let mut shown: Option<(ChannelId, TimelineView, ListState)> = None;
    // Per target: (refresh or open, new ListState, dropping the list left).
    let mut times: BTreeMap<&str, Vec<[f64; 3]>> = BTreeMap::new();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    for i in 0..SWITCHES {
        let (id, name) = &channels[(i + 1) % channels.len()];
        let mut dropped = 0.0;
        if let Some((left, view, list)) = shown.take() {
            kept.insert(left, view);
            let t = Instant::now();
            drop(list);
            dropped = ms(t);
        }
        let t = Instant::now();
        let view = match kept.remove(id) {
            Some(mut view) => {
                view.refresh()?;
                view
            }
            None => cache.open_channel(*id)?,
        };
        let refreshed = ms(t);
        let t = Instant::now();
        let list = ListState::new(view.len(), ListAlignment::Bottom, px(800.0));
        let built = ms(t);
        shown = Some((*id, view, list));
        if i >= WARMUP {
            times
                .entry(name)
                .or_default()
                .push([refreshed, built, dropped]);
        }
    }
    let median = |v: &[[f64; 3]], k: usize| {
        let mut x: Vec<f64> = v.iter().map(|t| t[k]).collect();
        x.sort_by(f64::total_cmp);
        x[x.len() / 2]
    };
    println!("| to | refresh kept view | new ListState | drop list left | n |");
    println!("|---|---|---|---|---|");
    for (name, v) in &times {
        println!(
            "| {name} | {:.3} | {:.3} | {:.3} | {} |",
            median(v, 0),
            median(v, 1),
            median(v, 2),
            v.len()
        );
    }
    Ok(())
}
