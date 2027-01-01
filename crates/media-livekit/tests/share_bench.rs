//! Screen-share measurements (M2b slice 5): what a share costs and how late it is, with
//! generated frames through YAPP's server and a real LiveKit. docs/benchmarks/share.md
//! has the results, the conditions and what these numbers can't tell.
//!
//! alice shares a [`TestPattern`] (moving bars, each frame stamped with the time it was
//! made, see `capture::stamp`) and says a 100 ms tone burst every second; bob watches.
//! One process, so CPU and memory are told apart by phase, each `YAPP_BENCH_SECONDS`
//! long (default 20):
//!
//! 1. **call**: the voice call only.
//! 2. **painting**: also a second pattern painting into a video source sent nowhere:
//!    what generating frames costs, which a real capture doesn't spend this way.
//! 3. **sharing**: alice shares, nobody watches: the sender's cost.
//! 4. **watching**: bob watches too: the watcher's cost, and the delay.
//! 5. **call again**: the share stopped: how far the call alone drifted since phase 1,
//!    a measure of the noise in the others.
//!
//! Measured in each phase:
//! - the process's CPU time over the phase (`ps`), as a share of one core, and its
//!   memory at the end (`footprint`, macOS);
//! - the voice: bob's loss and jitter of alice's audio (libwebrtc's stats), and when
//!   each burst is heard after it was said. That includes the headless talker's fixed
//!   queue (about 100 ms, see tests/mouth_to_ear.rs), so compare it between phases; it
//!   is not mouth-to-ear;
//! - the share, sent and received: bitrate, frame rate, and frames lost on the way:
//!   captured but not encoded (alice), sent but not decoded, dropped by the decoder,
//!   decoded but replaced before bob's app took them;
//! - capture-to-display delay: from the stamp, taken just before the frame goes to
//!   libwebrtc, to when bob's app takes the decoded frame (it doesn't include drawing
//!   it: GPUI shows it at the next refresh).
//!
//! A measurement, ignored by default (about two minutes a size at the default length). macOS only (it reads
//! memory with `footprint`). With a LiveKit running as in tests/calls.rs:
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test --release -p yapp-media-livekit --test media_livekit share_bench:: -- --ignored \
//!   --nocapture --test-threads=1
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use livekit::webrtc::video_source::VideoResolution;
use livekit::webrtc::video_source::native::NativeVideoSource;
use sqlx::PgPool;
use support::{Person, Stack, eventually, livekit};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{ShareTarget, ShareVideo};
use yapp_domain::ChannelId;
use yapp_media_livekit::capture::{FrameOut, FrameSize, ScreenSource as _, TestPattern, stamp};
use yapp_media_livekit::{Headless, Say};

const ALICE_HZ: f64 = 440.0;

/// A 100 ms burst of a tone at `hz` every second (frames are 10 ms), from silence;
/// notes when its first frame was asked for in `first`.
fn bursts(hz: f64, first: Arc<OnceLock<Instant>>) -> Say {
    let tone = Headless::tone(hz);
    Arc::new(move |n, frame| {
        first.get_or_init(Instant::now);
        if n % 100 < 10 {
            tone(n, frame);
        } else {
            frame.fill(0);
        }
    })
}

fn phase_length() -> Duration {
    let seconds = std::env::var("YAPP_BENCH_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    Duration::from_secs(seconds)
}

/// This process's CPU time so far (user and system), from `ps`.
fn cpu_time() -> Duration {
    let out = Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    // "[[hh:]mm:]ss.cc"
    let text = String::from_utf8_lossy(&out.stdout);
    let seconds = text.trim().split(':').fold(0.0, |total, part| {
        total * 60.0 + part.parse::<f64>().unwrap()
    });
    Duration::from_secs_f64(seconds)
}

/// This process's memory footprint (macOS's `phys_footprint`), in MiB.
fn footprint_mib() -> Option<f64> {
    let out = Command::new("footprint")
        .args(["-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("Footprint:"))?;
    let mut words = line.split("Footprint:").nth(1)?.split_whitespace();
    let value: f64 = words.next()?.parse().ok()?;
    match words.next()? {
        "KB" => Some(value / 1024.0),
        "MB" => Some(value),
        "GB" => Some(value * 1024.0),
        _ => None,
    }
}

/// Percentiles of `values`, sorted in place: (p50, p95, p99, max).
fn spread(values: &mut [f64]) -> Option<(f64, f64, f64, f64)> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let at = |p: f64| values[((values.len() - 1) as f64 * p).round() as usize];
    Some((at(0.5), at(0.95), at(0.99), values[values.len() - 1]))
}

fn ms(spread: Option<(f64, f64, f64, f64)>) -> String {
    spread.map_or("-".into(), |(p50, p95, p99, max)| {
        format!("p50 {p50:.1} ms, p95 {p95:.1} ms, p99 {p99:.1} ms, max {max:.1} ms")
    })
}

/// Everything measured in one phase.
#[derive(Default)]
struct Phase {
    name: &'static str,
    seconds: f64,
    cpu_percent: f64,
    footprint_mib: Option<f64>,
    voice_loss: Vec<f32>,
    voice_jitter_ms: Vec<f64>,
    burst_delay_ms: Vec<f64>,
    sent: Vec<ShareVideo>,
    received: Vec<ShareVideo>,
    /// Capture-to-display delays.
    delay_ms: Vec<f64>,
    /// Frames bob's app took, and those whose stamp didn't read back.
    taken: u64,
    unreadable: u64,
}

impl Phase {
    fn print(&mut self) {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        let loss: Vec<f64> = self
            .voice_loss
            .iter()
            .map(|l| f64::from(*l) * 100.0)
            .collect();
        println!("--- {} ({:.0} s)", self.name, self.seconds);
        println!(
            "  process CPU {:.1}% of a core, footprint {}",
            self.cpu_percent,
            self.footprint_mib
                .map_or("-".into(), |m| format!("{m:.0} MiB"))
        );
        println!(
            "  voice: loss {:.2}% (mean), jitter {:.1} ms (mean), burst heard after {}",
            mean(&loss),
            mean(&self.voice_jitter_ms),
            ms(spread(&mut self.burst_delay_ms.clone()))
        );
        for (side, samples) in [("sent", &self.sent), ("received", &self.received)] {
            let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
                continue;
            };
            let bitrates: Vec<f64> = samples
                .iter()
                .filter_map(|v| v.bitrate.map(f64::from))
                .collect();
            let rates: Vec<f64> = samples
                .iter()
                .filter_map(|v| v.frame_rate.map(f64::from))
                .collect();
            let frames = last.frames.unwrap_or(0) - first.frames.unwrap_or(0);
            // Saturating: the sender's count moves by a frame or two with what is in
            // the encoder at each sample.
            let dropped = last
                .dropped
                .unwrap_or(0)
                .saturating_sub(first.dropped.unwrap_or(0));
            println!(
                "  share {side}: {:.0} kbit/s (mean; max {:.0}), {:.1} fps (mean), {frames} \
                 frames, {dropped} dropped, at {:?}",
                mean(&bitrates) / 1000.0,
                bitrates.iter().copied().fold(0.0, f64::max) / 1000.0,
                mean(&rates),
                last.size,
            );
        }
        if self.taken > 0 {
            println!(
                "  frames taken by bob's app: {} ({:.1} a second, {} unreadable); \
                 capture-to-display {}",
                self.taken,
                self.taken as f64 / self.seconds,
                self.unreadable,
                ms(spread(&mut self.delay_ms.clone()))
            );
        }
    }
}

/// Measures `name`: samples once a second for the phase's length.
async fn measure(
    name: &'static str,
    alice: &Person,
    bob: &Person,
    first_burst: &OnceLock<Instant>,
    frames: &Arc<Mutex<Phase>>,
) -> Phase {
    let length = phase_length();
    *frames.lock().unwrap() = Phase::default();
    let (cpu_before, start) = (cpu_time(), Instant::now());
    let mut phase = Phase {
        name,
        ..Phase::default()
    };
    let mut bursts_checked = 0;
    while start.elapsed() < length {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Some(stats) = bob.client.call_stats() {
            if let Some(from) = stats.people.iter().find(|p| p.user == alice.id) {
                phase.voice_loss.extend(from.reception.loss);
                phase
                    .voice_jitter_ms
                    .extend(from.reception.jitter.map(|j| j.as_secs_f64() * 1000.0));
            }
            if let Some(share) = stats.shares.iter().find(|s| s.user == alice.id) {
                phase.received.push(share.video);
            }
        }
        if let Some(sent) = alice.client.call_stats().and_then(|s| s.share_sent) {
            phase.sent.push(sent);
        }
        // Bursts said in this phase, heard by now.
        let first = *first_burst.get().unwrap();
        let said = |k: u64| first + Duration::from_secs(k);
        while said(bursts_checked) < start {
            bursts_checked += 1;
        }
        while said(bursts_checked) + Duration::from_millis(900) < Instant::now() {
            let at = said(bursts_checked);
            if let Some(heard) = bob.ear.onset_after(alice.id, at)
                && heard < at + Duration::from_millis(900)
            {
                phase
                    .burst_delay_ms
                    .push((heard - at).as_secs_f64() * 1000.0);
            }
            bursts_checked += 1;
        }
    }
    let elapsed = start.elapsed();
    phase.seconds = elapsed.as_secs_f64();
    phase.cpu_percent = (cpu_time() - cpu_before).as_secs_f64() / phase.seconds * 100.0;
    phase.footprint_mib = footprint_mib();
    let watched = std::mem::take(&mut *frames.lock().unwrap());
    phase.delay_ms = watched.delay_ms;
    phase.taken = watched.taken;
    phase.unreadable = watched.unreadable;
    phase
}

async fn bench(pool: PgPool, size: FrameSize, fps: u32) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    println!(
        "=== {}x{} at {fps} fps, generated frames, phases of {:?}",
        size.width,
        size.height,
        phase_length()
    );
    let stack = Stack::start(pool, &lk).await;
    let first_burst = Arc::new(OnceLock::new());
    let pattern = TestPattern::new(size, fps);
    let alice = stack
        .sign_in_sharing_saying(
            "alice",
            ALICE_HZ,
            bursts(ALICE_HZ, first_burst.clone()),
            Arc::new(pattern.clone()),
        )
        .await;
    let bob = stack.sign_in("bob", 660.0).await;
    let lounge: ChannelId = stack.everyone_joins(&alice, &[&alice, &bob]).await;
    let heard = || async {
        bob.ear
            .loud_since(alice.id, Instant::now() - Duration::from_secs(1))
    };
    assert!(eventually(heard).await, "bob hears alice's bursts");

    // Frames bob's app takes, while he watches: each one's delay from its stamp.
    let frames = Arc::new(Mutex::new(Phase::default()));
    let taking = {
        let (client, frames, sharer) = (bob.client.clone(), frames.clone(), alice.id);
        let mut events = client.events();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(ClientEvent::ShareFrame { share }) if share.user == sharer => {
                        let Some(frame) = client.share_frame(sharer) else {
                            continue;
                        };
                        let age = stamp::read_frame(&frame).map(stamp::age);
                        let mut f = frames.lock().unwrap();
                        f.taken += 1;
                        match age {
                            Some(age) => f.delay_ms.push(age.as_secs_f64() * 1000.0),
                            None => f.unreadable += 1,
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
            }
        })
    };

    let mut phases = vec![measure("call", &alice, &bob, &first_burst, &frames).await];

    {
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        let nowhere = FrameOut::new(NativeVideoSource::new(resolution, true), size, |_| {});
        let alone = TestPattern::new(size, fps);
        let open = alone.open(ShareTarget::Screen(1), true, &|| true).unwrap();
        let _painting = open.start(nowhere).unwrap();
        phases.push(measure("painting", &alice, &bob, &first_burst, &frames).await);
    }

    alice
        .client
        .share_screen(ShareTarget::Screen(1))
        .await
        .unwrap();
    let shown = || async {
        bob.client
            .voice_in(lounge)
            .iter()
            .any(|s| s.user_id == alice.id && s.sharing.is_some())
    };
    assert!(eventually(shown).await, "bob sees alice share");
    tokio::time::sleep(Duration::from_secs(3)).await;
    phases.push(measure("sharing", &alice, &bob, &first_burst, &frames).await);

    bob.client.watch_share(alice.id);
    let watching = || async { frames.lock().unwrap().taken > 0 };
    assert!(eventually(watching).await, "bob's first frame");
    tokio::time::sleep(Duration::from_secs(3)).await;
    phases.push(measure("watching", &alice, &bob, &first_burst, &frames).await);

    bob.client.unwatch_share(alice.id);
    alice.client.stop_screen_share().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    phases.push(measure("call again", &alice, &bob, &first_burst, &frames).await);

    for phase in &mut phases {
        phase.print();
    }
    taking.abort();
    drop(pattern);
    stack.shutdown(vec![alice, bob]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement, run by hand (see the header)"]
async fn share_1080p60(pool: PgPool) {
    let size = FrameSize {
        width: 1920,
        height: 1080,
    };
    bench(pool, size, 60).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement, run by hand (see the header)"]
async fn share_1080p30(pool: PgPool) {
    let size = FrameSize {
        width: 1920,
        height: 1080,
    };
    bench(pool, size, 30).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement, run by hand (see the header)"]
async fn share_720p30(pool: PgPool) {
    let size = FrameSize {
        width: 1280,
        height: 720,
    };
    bench(pool, size, 30).await;
}
