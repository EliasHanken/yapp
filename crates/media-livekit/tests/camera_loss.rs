//! What a camera costs its sender, and shows its watchers, while they lose packets: key
//! frames, what is sent, the sender's CPU and the freezes, by how much is lost and how many
//! watch (docs/benchmarks/voice.md, "Watchers who lose packets"). Made to compare
//! LiveKit's limits on how often a sender is asked for a key frame (`rtc.pli_throttle`).
//!
//! The sender is a process of its own, so that its CPU is told from the watchers'. All
//! have headless voices that say nothing. The camera is painted: a picture that moves and
//! has grain, for a small layer of some size. Every watcher draws it small. A relay
//! (tests/support/relay.rs) loses packets on their way from LiveKit to the watchers;
//! nobody loses any on the way there.
//!
//! Skipped unless `YAPP_CAMERA_LOSS` names two UDP ports as `YAPP_JOIN_RIG` does in
//! tests/instant_join.rs, whose header says how to start a LiveKit for it. Without its way
//! out, or LiveKit in Docker finds this computer's own address, which is shorter than the
//! relay's 40 ms, and all goes by there. Release builds only are worth comparing:
//!
//! ```sh
//! docker run … --cap-add NET_ADMIN …   # as in tests/instant_join.rs
//! docker exec yapp-join-livekit ip route del default
//! YAPP_CAMERA_LOSS=17962:17972 YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17970 … \
//!   cargo test --release -p yapp-media-livekit --test camera_loss -- --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use support::camera_rig::{call, cpu_time, media, pass};
use support::{LiveKitEnv, eventually, livekit, relay};
use yapp_client_core::call::{Call, CameraSetup, MediaPass, ShareFrames, ShareRecovery, TileSize};
use yapp_domain::{ChannelId, UserId};

const PORTS: &str = "YAPP_CAMERA_LOSS";
const SENDER: &str = "YAPP_CAMERA_LOSS_SENDER";
/// The last is far past what a call is usable at: does the limit matter even there?
const LOSSES: [f64; 4] = [0.01, 0.03, 0.05, 0.2];
const WATCHERS: [usize; 2] = [2, 8];
/// To LiveKit and back: a lost packet asked for again comes that much later.
const ROUND_TRIP: Duration = Duration::from_millis(40);
/// Before measuring: LiveKit and the encoder find their rates.
const SETTLE: Duration = Duration::from_secs(8);
const MEASURED: Duration = Duration::from_secs(20);
const TILE: TileSize = TileSize {
    width: 320,
    height: 180,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_while_its_watchers_lose_packets() {
    let (Some(lk), Ok(ports)) = (livekit(), std::env::var(PORTS)) else {
        eprintln!("skipped: see the header");
        return;
    };
    let (given, reached) = ports.split_once(':').expect("two ports");
    let port = |port: &str| SocketAddr::from(([127, 0, 0, 1], port.parse().unwrap()));
    let (given, reached) = (port(given), port(reached));
    println!(
        "{:>5} {:>8} {:>11} {:>12} {:>9} {:>17} {:>14} {:>9} {:>14}",
        "lost",
        "watchers",
        "keyframes/s",
        "sent kbit/s",
        "CPU %",
        "freezes/min each",
        "frozen % each",
        "asked/s",
        "lost/s each"
    );
    for share in LOSSES {
        for watchers in WATCHERS {
            measure(&lk, given, reached, share, watchers).await;
        }
    }
}

async fn measure(
    lk: &LiveKitEnv,
    given: SocketAddr,
    reached: SocketAddr,
    share: f64,
    watchers: usize,
) {
    let (media, channel, ada) = (media(lk), ChannelId::new(), UserId::new());
    let udp = relay::udp(given, reached, ROUND_TRIP).await;
    let its_pass = pass(&media, ada, channel);
    let mut sender = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["the_sender", "--exact", "--nocapture"])
        .env(SENDER, format!("{}\n{}", its_pass.url, its_pass.token))
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let room = channel.to_string();
    let on_camera = || async {
        let published = media.published(&room).await.unwrap();
        published.iter().any(|(_, source)| source == "CAMERA")
    };
    assert!(eventually(on_camera).await, "the sender's camera is on");

    udp.lose(share);
    let ada = ada.to_string();
    let mut watching = Vec::new();
    for _ in 0..watchers {
        let watcher = call(pass(&media, UserId::new(), channel)).await;
        watcher.watch_camera(&ada, TILE, ShareFrames::new(|_| {}));
        watching.push(watcher);
    }
    tokio::time::sleep(SETTLE).await;

    let its_id = sender.id().expect("it runs");
    let before = totals(&watching, &ada).await;
    let (sent, cpu, start) = (udp.bytes_from_the_sound(), cpu_time(its_id), Instant::now());
    tokio::time::sleep(MEASURED).await;
    let after = totals(&watching, &ada).await;
    let seconds = start.elapsed().as_secs_f64();
    let sent = (udp.bytes_from_the_sound() - sent) as f64 * 8.0 / 1_000.0 / seconds;
    assert!(sent > 0.0, "all goes round the relay: see the header");
    let cpu = (cpu_time(its_id) - cpu).as_secs_f64() / seconds * 100.0;

    let each: Vec<[f64; 5]> = before
        .iter()
        .zip(&after)
        .map(|(was, now)| {
            [
                (now.keyframes - was.keyframes) as f64 / seconds,
                (now.freezes - was.freezes) as f64 * 60.0 / seconds,
                (now.frozen - was.frozen).as_secs_f64() / seconds * 100.0,
                (now.keyframes_asked - was.keyframes_asked) as f64 / seconds,
                now.packets_lost.saturating_sub(was.packets_lost) as f64 / seconds,
            ]
        })
        .collect();
    let mean = |i: usize| each.iter().map(|e| e[i]).sum::<f64>() / each.len() as f64;
    // All are sent the same ones; who got the most missed the fewest.
    let keyframes = each.iter().map(|e| e[0]).fold(0.0, f64::max);
    println!(
        "{:>4.0}% {watchers:>8} {keyframes:>11.2} {sent:>12.0} {cpu:>9.1} {:>17.1} {:>14.1} {:>9.2} {:>14.2}",
        share * 100.0,
        mean(1),
        mean(2),
        mean(3),
        mean(4)
    );

    for watcher in watching {
        watcher.hang_up().await;
    }
    sender.kill().await.unwrap();
    udp.stop().await;
}

/// How `ada`'s camera has fared so far with each of `watching`.
async fn totals(watching: &[Box<dyn Call>], ada: &str) -> Vec<ShareRecovery> {
    let mut totals = Vec::new();
    for watcher in watching {
        let stats = watcher.stats().await.unwrap();
        let camera = stats.cameras.iter().find(|c| c.identity == ada);
        let recovery = camera.and_then(|camera| camera.video.recovery);
        totals.push(recovery.expect("it watches"));
    }
    totals
}

/// Someone with their camera on, in a process of their own.
#[tokio::test(flavor = "multi_thread")]
async fn the_sender() {
    let Ok(told) = std::env::var(SENDER) else {
        return;
    };
    let (url, token) = told.split_once('\n').unwrap();
    let sender = call(MediaPass {
        url: url.into(),
        token: token.into(),
        microphone: true,
        share_max_kbps: None,
    })
    .await;
    sender.start_camera(CameraSetup::default()).await.unwrap();
    std::future::pending::<()>().await;
}
