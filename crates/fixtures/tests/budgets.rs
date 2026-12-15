//! The threads benchmark guard (plan 2026-12-15-threads, slice 2), headless: the cache
//! work behind a channel switch, a scroll window and a thread open, on fixture v2
//! against v1 on the same build. Frames come on top: `--bench-switch` and
//! `--bench-thread` measure them (docs/benchmarks/threads.md).
//!
//!   cargo test --release -p yapp-fixtures --test budgets -- --ignored --test-threads 1
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Instant;

use yapp_client_core::cache::{Cache, Timeline, TimelineView};
use yapp_domain::ChannelId;
use yapp_fixtures::{FixtureSpec, generate};

/// The painted budgets (docs/benchmarks/README.md): a switch or a thread open p95 ≤
/// 50 ms, a scroll frame p95 ≤ 16.7 ms. The cache's part must leave most of that to
/// layout and paint, so it gets a fifth.
const SWITCH_CACHE_P95_MS: f64 = 10.0;
const THREAD_CACHE_P95_MS: f64 = 10.0;
const WINDOW_CACHE_P95_MS: f64 = 16.7 / 5.0;
/// v2 may be this much slower than v1 before it counts as a regression rather than
/// run-to-run noise: 25 %, and never less than 0.3 ms for times that small.
const NOISE_RATIO: f64 = 1.25;
const NOISE_FLOOR_MS: f64 = 0.3;
/// Rows the list reads at a time (`message_list.rs`).
const CHUNK: usize = 128;
const RUNS: usize = 100;

struct Built {
    _dir: tempfile::TempDir,
    cache: Cache,
    general: ChannelId,
}

async fn build(spec: &FixtureSpec) -> Built {
    let d = generate(spec);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.sqlite3");
    let cache = Cache::open(&path).unwrap();
    cache
        .import_snapshot(d.workspaces.clone(), d.users.clone(), d.messages)
        .await
        .unwrap();
    cache.close().await;
    let general = d.workspaces[0]
        .channels
        .iter()
        .find(|c| c.name == "general")
        .unwrap()
        .id;
    Built {
        _dir: dir,
        cache: Cache::open(&path).unwrap(),
        general,
    }
}

/// p95 in ms of `f` over [`RUNS`] runs, after 10 to warm up.
fn p95(mut f: impl FnMut()) -> f64 {
    for _ in 0..10 {
        f();
    }
    let mut times: Vec<f64> = (0..RUNS)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[(RUNS * 95).div_ceil(100) - 1]
}

/// A switch back into `general`: refresh its kept view and read the newest rows.
fn switch_into(view: &mut TimelineView) {
    view.refresh().unwrap();
    let n = view.len();
    assert_eq!(view.rows(n - CHUNK..n).unwrap().len(), CHUNK);
}

/// A scroll window in the middle of `general`.
fn window(view: &TimelineView) {
    assert_eq!(view.rows(50_000..50_000 + CHUNK).unwrap().len(), CHUNK);
}

fn within_noise(name: &str, v1: f64, v2: f64) {
    println!("{name}: v1 p95 {v1:.3} ms, v2 p95 {v2:.3} ms");
    assert!(
        v2 <= (v1 * NOISE_RATIO).max(v1 + NOISE_FLOOR_MS),
        "{name}: v2 p95 {v2:.3} ms is worse than v1's {v1:.3} ms beyond noise"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "performance guard; run with --release -- --ignored"]
async fn v2_threads_keep_channels_as_fast_as_v1() {
    let (v1, v2) = (
        build(&FixtureSpec::v1()).await,
        build(&FixtureSpec::v2()).await,
    );
    let mut views = [&v1, &v2].map(|b| b.cache.open_channel(b.general).unwrap());
    assert_eq!(views[0].len(), views[1].len(), "thread replies stay out");
    let [view1, view2] = &mut views;
    let switch = [p95(|| switch_into(view1)), p95(|| switch_into(view2))];
    let scroll = [p95(|| window(view1)), p95(|| window(view2))];
    within_noise("switch into general", switch[0], switch[1]);
    within_noise("scroll window in general", scroll[0], scroll[1]);
    assert!(
        switch[1] <= SWITCH_CACHE_P95_MS,
        "switch {:.3} ms",
        switch[1]
    );
    assert!(
        scroll[1] <= WINDOW_CACHE_P95_MS,
        "window {:.3} ms",
        scroll[1]
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "performance guard; run with --release -- --ignored"]
async fn v2_opens_its_5000_reply_thread_within_budget() {
    let v2 = build(&FixtureSpec::v2()).await;
    let root = v2.cache.busiest_thread(v2.general).unwrap().unwrap();
    let timeline = Timeline::Thread {
        channel: v2.general,
        root,
    };
    let open = p95(|| {
        let view = v2.cache.open_timeline(timeline).unwrap();
        let n = view.len();
        assert_eq!(n, 5_000);
        assert_eq!(view.rows(n - CHUNK..n).unwrap().len(), CHUNK);
    });
    println!("open the 5,000-reply thread: p95 {open:.3} ms");
    assert!(open <= THREAD_CACHE_P95_MS, "thread open {open:.3} ms");
}
