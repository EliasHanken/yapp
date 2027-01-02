//! What the cameras on a call's stage cost whoever looks at them, by how big their tiles
//! are: what arrives, in which sizes, and the CPU it takes to receive and decode them. The
//! stage asks for each camera at the size its tile shows it
//! ([`yapp_client_core::call::sizes_asked`]); before, every tile was 256 × 144 points.
//!
//! One process sends: four or nine people with their cameras on, a painted picture that
//! moves (tests/support/camera_rig.rs), in the three layers a camera has. This one watches
//! them all, at the sizes each stage asks, so its CPU is told from the senders'. Nothing is
//! drawn: what the app's window costs on top of decoding isn't in these numbers.
//!
//! A measurement, not a check: it prints a table and asserts only that every camera
//! arrives. Skipped unless `YAPP_MEASURE_TILES=1` and a LiveKit runs (tests/calls.rs's
//! header says how). It takes about a minute; `YAPP_MEASURE_TILES=all` also measures
//! screens with one pixel a point:
//!
//! ```sh
//! YAPP_MEASURE_TILES=1 YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test -p yapp-media-livekit --test tile_cost -- --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use support::camera_rig::{call, cpu_time, media, pass};
use support::{eventually, livekit};
use yapp_client_core::call::{
    Call, CameraLook, CameraSetup, MediaPass, ShareFrames, ShareVideo, TileSize, TileSizes,
    sizes_asked,
};
use yapp_domain::{ChannelId, UserId};

const MEASURE: &str = "YAPP_MEASURE_TILES";
/// For the process that sends: each one's address and pass, a line each.
const SENDERS: &str = "YAPP_TILE_COST_SENDERS";
/// Once every camera comes in the size it should: the encoders find their rates.
const SETTLE: Duration = Duration::from_secs(2);
/// The longest wait for that; what came is in the table either way.
const SWITCHING: Duration = Duration::from_secs(8);
const MEASURED: Duration = Duration::from_secs(5);

const fn tile(width: u32, height: u32) -> TileSize {
    TileSize { width, height }
}

/// A stage: what it's called, and how big a tile of it is in pixels with four others'
/// cameras and with nine (you have a tile too). As the grid gives them where the tiles
/// have 876 × 360 points of a 1200 × 760 window, and 2236 × 780 of a 2560 × 1440 one, on a
/// screen with two pixels a point.
const STAGES: [(&str, TileSize, TileSize); 3] = [
    ("before: 256x144 points", tile(512, 288), tile(512, 288)),
    ("1200x760 window", tile(570, 350), tile(402, 226)),
    ("2560x1440 window", tile(1368, 770), tile(878, 658)),
];
/// The same with one pixel a point, as on many Windows computers.
const COARSE: [(&str, TileSize, TileSize); 3] = [
    ("before, 1 px a point", tile(256, 144), tile(256, 144)),
    ("1200x760, 1 px a point", tile(285, 175), tile(201, 113)),
    ("2560x1440, 1 px a point", tile(684, 385), tile(439, 329)),
];

#[tokio::test(flavor = "multi_thread")]
async fn what_cameras_cost_by_the_size_of_their_tiles() {
    let (Some(lk), Ok(which)) = (livekit(), std::env::var(MEASURE)) else {
        eprintln!("skipped: see the header");
        return;
    };
    let stages = match which.as_str() {
        "all" => [STAGES, COARSE].concat(),
        _ => STAGES.to_vec(),
    };
    println!(
        "{:>7} {:<24} {:>9} {:<22} {:>11} {:>9} {:>10} {:>10}",
        "cameras", "stage", "tile px", "came", "got kbit/s", "frames/s", "watch CPU%", "send CPU%"
    );
    for cameras in [4, 9] {
        let (media, channel) = (media(&lk), ChannelId::new());
        let people: Vec<UserId> = (0..cameras).map(|_| UserId::new()).collect();
        let passes: Vec<String> = (people.iter())
            .map(|user| pass(&media, *user, channel))
            .map(|pass| format!("{}\n{}", pass.url, pass.token))
            .collect();
        let mut senders = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["the_senders", "--exact", "--nocapture"])
            .env(SENDERS, passes.join("\n"))
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let room = channel.to_string();
        let all_on = || async {
            let published = media.published(&room).await.unwrap();
            let on = published.iter().filter(|(_, source)| source == "CAMERA");
            on.count() == cameras
        };
        assert!(eventually(all_on).await, "{cameras} cameras are on");

        let watcher = call(pass(&media, UserId::new(), channel)).await;
        for (nth, (stage, four, nine)) in stages.iter().copied().enumerate() {
            let size = if cameras == 4 { four } else { nine };
            let asked = sizes_asked(&TileSizes::all(size), &people);
            for user in &people {
                let (identity, size) = (user.to_string(), asked[user]);
                match nth {
                    0 => watcher.watch_camera(&identity, size, ShareFrames::new(|_| {})),
                    _ => watcher.resize_camera(&identity, size),
                }
            }
            came_in_size(&*watcher, &asked).await;
            tokio::time::sleep(SETTLE).await;
            let row = measure(&*watcher, senders.id().expect("it runs")).await;
            assert_eq!(row.arriving, cameras, "{stage}: every camera arrives");
            println!(
                "{cameras:>7} {stage:<24} {:>9} {:<22} {:>11.0} {:>9.1} {:>10.1} {:>10.1}",
                format!("{}x{}", size.width, size.height),
                row.sizes,
                row.kilobits,
                row.frames,
                row.watching,
                row.sending,
            );
        }
        watcher.hang_up().await;
        senders.kill().await.unwrap();
    }
}

/// What a stretch of watching took.
struct Row {
    /// Cameras something came from.
    arriving: usize,
    /// How many of them came in which height.
    sizes: String,
    /// Video received from all together, in kbit/s.
    kilobits: f64,
    /// Frames decoded a second, each camera's on average.
    frames: f64,
    /// CPU of this process and of the senders', in percent of one core.
    watching: f64,
    sending: f64,
}

async fn measure(watcher: &dyn Call, senders: u32) -> Row {
    let me = std::process::id();
    // Rates are since the last time they were asked for.
    watcher.stats().await.unwrap();
    let (mine, theirs, start) = (cpu_time(me), cpu_time(senders), Instant::now());
    tokio::time::sleep(MEASURED).await;
    let stats = watcher.stats().await.unwrap();
    let seconds = start.elapsed().as_secs_f64();
    let share = |cpu: Duration, before: Duration| (cpu - before).as_secs_f64() / seconds * 100.0;
    let (watching, sending) = (share(cpu_time(me), mine), share(cpu_time(senders), theirs));
    let videos: Vec<_> = stats.cameras.iter().map(|camera| camera.video).collect();
    let bits: u32 = videos.iter().filter_map(|video| video.bitrate).sum();
    let frames: f32 = videos.iter().filter_map(|video| video.frame_rate).sum();
    let arriving = (videos.iter())
        .filter(|video| video.bitrate.is_some_and(|bits| bits > 0))
        .count();
    Row {
        arriving,
        sizes: named(&heights(&videos)),
        kilobits: f64::from(bits) / 1_000.0,
        frames: f64::from(frames) / videos.len().max(1) as f64,
        watching,
        sending,
    }
}

/// Waits until every camera comes in the layer that fits what's asked for it, or until
/// that has taken too long.
async fn came_in_size(watcher: &dyn Call, asked: &HashMap<UserId, TileSize>) {
    let mut wanted: Vec<u32> = asked.values().map(|size| layer(*size)).collect();
    wanted.sort_unstable();
    let until = Instant::now() + SWITCHING;
    while Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let stats = watcher.stats().await.unwrap();
        let videos: Vec<_> = stats.cameras.iter().map(|camera| camera.video).collect();
        if heights(&videos) == wanted {
            return;
        }
    }
}

/// The height of the layer the media server picks for `size`: the smallest that fills it.
fn layer(size: TileSize) -> u32 {
    match (size.width, size.height) {
        (..=320, ..=180) => 180,
        (..=640, ..=360) => 360,
        _ => 720,
    }
}

/// How high the last picture of each of `videos` was, from the lowest.
fn heights(videos: &[ShareVideo]) -> Vec<u32> {
    let sizes = videos.iter().filter_map(|video| video.size);
    let mut heights: Vec<u32> = sizes.map(|(_, height)| height).collect();
    heights.sort_unstable();
    heights
}

/// `heights`, in order, as "6 x 360p, 3 x 720p".
fn named(heights: &[u32]) -> String {
    let same = heights.chunk_by(|a, b| a == b);
    let said: Vec<String> = same.map(|h| format!("{} x {}p", h.len(), h[0])).collect();
    said.join(", ")
}

/// Everyone who sends, in a process of their own.
#[tokio::test(flavor = "multi_thread")]
async fn the_senders() {
    let Ok(told) = std::env::var(SENDERS) else {
        return;
    };
    let lines: Vec<&str> = told.lines().collect();
    let mut sending = Vec::new();
    for pass in lines.chunks(2) {
        let sender = call(MediaPass {
            url: pass[0].into(),
            token: pass[1].into(),
            microphone: true,
            share_max_kbps: None,
        })
        .await;
        // As it is: a softened room would be most of what's measured, and less to encode.
        sender.set_camera_look(CameraLook::None);
        sender.start_camera(CameraSetup::default()).await.unwrap();
        sending.push(sender);
    }
    std::future::pending::<()>().await;
}
