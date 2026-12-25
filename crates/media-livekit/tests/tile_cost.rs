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
//! header says how). It takes about five minutes:
//!
//! ```sh
//! YAPP_MEASURE_TILES=1 YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test -p yapp-media-livekit --test tile_cost -- --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use support::camera_rig::{call, cpu_time, media, pass};
use support::{eventually, livekit};
use yapp_client_core::call::{
    Call, CameraSetup, MediaPass, ShareFrames, TileSize, TileSizes, sizes_asked,
};
use yapp_domain::{ChannelId, UserId};

const MEASURE: &str = "YAPP_MEASURE_TILES";
/// For the process that sends: each one's address and pass, a line each.
const SENDERS: &str = "YAPP_TILE_COST_SENDERS";
/// Before measuring: LiveKit switches layers, and the encoders find their rates.
const SETTLE: Duration = Duration::from_secs(8);
const MEASURED: Duration = Duration::from_secs(12);

const fn tile(width: u32, height: u32) -> TileSize {
    TileSize { width, height }
}

/// A stage: what it's called, and how big a tile of it is in pixels with four others'
/// cameras and with nine (you have a tile too). As the grid gives them where the tiles
/// have 876 × 360 points of a 1200 × 760 window, and 2236 × 780 of a 2560 × 1440 one.
const STAGES: [(&str, TileSize, TileSize); 5] = [
    (
        "before: 256x144 points, 2 px a point",
        tile(512, 288),
        tile(512, 288),
    ),
    (
        "1200x760 window, 1 px a point",
        tile(285, 175),
        tile(201, 113),
    ),
    (
        "1200x760 window, 2 px a point",
        tile(570, 350),
        tile(402, 226),
    ),
    (
        "2560x1440 window, 1 px a point",
        tile(684, 385),
        tile(439, 329),
    ),
    (
        "2560x1440 window, 2 px a point",
        tile(1368, 770),
        tile(878, 658),
    ),
];

#[tokio::test(flavor = "multi_thread")]
async fn what_cameras_cost_by_the_size_of_their_tiles() {
    let (Some(lk), Ok(_)) = (livekit(), std::env::var(MEASURE)) else {
        eprintln!("skipped: see the header");
        return;
    };
    println!(
        "{:>7} {:<38} {:>9} {:<22} {:>11} {:>9} {:>10} {:>10}",
        "cameras",
        "stage",
        "tile px",
        "asked for",
        "got kbit/s",
        "frames/s",
        "watch CPU%",
        "send CPU%"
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
        for (nth, (stage, four, nine)) in STAGES.into_iter().enumerate() {
            let size = if cameras == 4 { four } else { nine };
            let asked = sizes_asked(&TileSizes::all(size), &people);
            for user in &people {
                let (identity, size) = (user.to_string(), asked[user]);
                match nth {
                    0 => watcher.watch_camera(&identity, size, ShareFrames::new(|_| {})),
                    _ => watcher.resize_camera(&identity, size),
                }
            }
            tokio::time::sleep(SETTLE).await;
            let row = measure(&*watcher, senders.id().expect("it runs")).await;
            assert_eq!(row.arriving, cameras, "{stage}: every camera arrives");
            println!(
                "{cameras:>7} {stage:<38} {:>9} {:<22} {:>11.0} {:>9.1} {:>10.1} {:>10.1}",
                format!("{}x{}", size.width, size.height),
                layers(asked.values()),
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
        kilobits: f64::from(bits) / 1_000.0,
        frames: f64::from(frames) / videos.len().max(1) as f64,
        watching,
        sending,
    }
}

/// How many of `asked` get which of a camera's layers, as the media server picks them:
/// the smallest that fills what's asked for.
fn layers<'a>(asked: impl Iterator<Item = &'a TileSize>) -> String {
    let mut count = [0; 3];
    for size in asked {
        let layer = match (size.width, size.height) {
            (..=320, ..=180) => 0,
            (..=640, ..=360) => 1,
            _ => 2,
        };
        count[layer] += 1;
    }
    let named = ["180p", "360p", "720p"].into_iter().zip(count);
    let said: Vec<String> = named
        .filter(|(_, count)| *count > 0)
        .map(|(layer, count)| format!("{count} x {layer}"))
        .collect();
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
        })
        .await;
        sender.start_camera(CameraSetup::default()).await.unwrap();
        sending.push(sender);
    }
    std::future::pending::<()>().await;
}
